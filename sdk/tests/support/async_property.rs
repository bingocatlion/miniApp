//! Run generated cases on the enclosing async test's executor.

use futures::FutureExt;
use proptest::{
    strategy::Strategy,
    test_runner::{Config, TestCaseError, TestCaseResult, TestRunner},
};
use std::{future::Future, panic::AssertUnwindSafe, thread};
use tokio::sync::{mpsc, oneshot};

/// Generates and shrinks cases off the runtime, including when Tokio time is paused.
pub(crate) async fn run_property<S, Make, Check, Case>(config: Config, make: Make, check: Check)
where
    S: Strategy,
    S::Value: Send + 'static,
    Make: FnOnce() -> S + Send + 'static,
    Check: Fn(S::Value) -> Case,
    Case: Future<Output = TestCaseResult>,
{
    let (submit, mut cases) = mpsc::channel::<(S::Value, oneshot::Sender<TestCaseResult>)>(1);
    let (finished, result) = oneshot::channel();
    // Tokio's blocking pool suspends automatic clock advance while it has work.
    thread::spawn(move || {
        let outcome = TestRunner::new(config).run(&make(), |input| {
            let (complete, reply) = oneshot::channel();
            submit
                .blocking_send((input, complete))
                .expect("async test ended");
            reply.blocking_recv().expect("property case was cancelled")
        });
        drop(submit);
        let _ = finished.send(outcome);
    });

    while let Some((input, complete)) = cases.recv().await {
        let outcome = AssertUnwindSafe(async { check(input).await })
            .catch_unwind()
            .await
            .unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("property case panicked");
                Err(TestCaseError::fail(message.to_owned()))
            });
        complete.send(outcome).expect("property runner ended");
    }

    result.await.expect("property runner panicked").unwrap();
}

/// Declares async Proptest cases with per-test Tokio settings and persistence.
macro_rules! async_proptest {
    (#![proptest_config($config:expr)] $($tests:tt)+) => {
        async_proptest!(@tests $config; $($tests)+);
    };
    (@tests $config:expr; $(
        $(#[$attribute:meta])*
        async fn $name:ident($($input:ident in $strategy:expr),+ $(,)?) $body:block
    )+) => {
        $(
            $(#[$attribute])*
            async fn $name() {
                $crate::async_property::run_property(
                    ::proptest::test_runner::Config {
                        source_file: Some(file!()),
                        test_name: Some(concat!(module_path!(), "::", stringify!($name))),
                        ..$config
                    },
                    || ($($strategy,)+),
                    |($($input,)+)| async move $body,
                ).await;
            }
        )+
    };
    ($($tests:tt)+) => {
        async_proptest!(@tests ::proptest::test_runner::Config::default(); $($tests)+);
    };
}

pub(crate) use async_proptest;

//! Adapts Proptest's synchronous runner to SDK operations on an async test host.

use proptest::{
    strategy::Strategy,
    test_runner::{Config, TestCaseResult, TestRunner},
};
use std::future::Future;
use tokio::sync::oneshot;

/// Generates and shrinks on the blocking pool while the test runtime awaits each case.
pub(crate) async fn run_property<S, Make, Check, Case>(
    make_strategy: Make,
    source_file: &'static str,
    test_name: &'static str,
    check: Check,
) where
    S: Strategy,
    Make: FnOnce() -> S + Send + 'static,
    Check: Fn(S::Value) -> Case + Send + 'static,
    Case: Future<Output = TestCaseResult> + Send + 'static,
{
    let executor = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let config = Config {
            source_file: Some(source_file),
            test_name: Some(test_name),
            ..Config::with_cases(100)
        };
        TestRunner::new(config)
            .run(&make_strategy(), |input| {
                let operation = check(input);
                let (done, result) = oneshot::channel();
                executor.spawn(async move {
                    let _ = done.send(operation.await);
                });
                result.blocking_recv().expect("property case task aborted")
            })
            .unwrap();
    })
    .await
    .expect("async property runner failed");
}

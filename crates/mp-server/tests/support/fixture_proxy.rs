/// A loopback proxy whose shutdown ends every connection to a disposable fixture.
pub struct FixtureProxy {
    pub address: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl FixtureProxy {
    /// Opens a dedicated address so the test can disconnect one dependency independently.
    pub async fn start(upstream: std::net::SocketAddr) -> Self {
        use tokio::{
            io::copy_bidirectional,
            net::{TcpListener, TcpStream},
            task::JoinSet,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut client, _)) = accepted else { break };
                        connections.spawn(async move {
                            if let Ok(mut server) = TcpStream::connect(upstream).await {
                                let _ = copy_bidirectional(&mut client, &mut server).await;
                            }
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self { address, task }
    }

    /// Closes the listener and stops all accepted connections.
    pub async fn stop(mut self) {
        self.task.abort();
        assert!((&mut self.task).await.unwrap_err().is_cancelled());
    }
}

impl Drop for FixtureProxy {
    /// Cleans up the fixture even if an assertion panics.
    fn drop(&mut self) {
        self.task.abort();
    }
}

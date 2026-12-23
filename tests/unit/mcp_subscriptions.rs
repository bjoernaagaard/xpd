use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rmcp::task_manager::TaskManager;

use super::root::{ProjectPolicy, ProjectRoot};
use super::surfaces::CatalogCache;
use super::{McpOptions, McpTransport, run_http_server};

const DEADLINE: Duration = Duration::from_secs(5);

fn open_subscription(port: u16) -> TcpStream {
    let payload = r#"{"jsonrpc":"2.0","id":1,"method":"subscriptions/listen","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"gate","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}},"notifications":{"resourcesListChanged":true}}}"#;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(DEADLINE)).unwrap();
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2026-07-28\r\n\
         Mcp-Method: subscriptions/listen\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    )
    .unwrap();
    let mut seen = String::new();
    let mut chunk = [0u8; 1024];
    while !seen.contains("notifications/subscriptions/acknowledged") {
        let read = stream
            .read(&mut chunk)
            .unwrap_or_else(|err| panic!("no acknowledgment ({err}): {seen}"));
        assert!(read > 0, "stream ended without an acknowledgment: {seen}");
        seen.push_str(&String::from_utf8_lossy(&chunk[..read]));
    }
    stream
}

#[tokio::test(flavor = "multi_thread")]
async fn http_disconnect_releases_the_subscription() {
    let dir = tempfile::TempDir::new().unwrap();
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (_, options) = McpOptions::resolve(
        Some(dir.path()),
        McpTransport::Http,
        "127.0.0.1".to_owned(),
        port,
    )
    .unwrap();
    let policy = Arc::new(ProjectPolicy::Fixed(ProjectRoot::at(dir.path()).unwrap()));
    let catalogs = Arc::new(CatalogCache::new());
    let served = Arc::clone(&catalogs);
    let server = tokio::spawn(async move {
        run_http_server(policy, Arc::new(TaskManager::new()), served, &options).await
    });
    tokio::time::timeout(DEADLINE, async {
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the HTTP server must start");
    let idle = Arc::strong_count(&catalogs);

    let stream = open_subscription(port);
    assert!(
        Arc::strong_count(&catalogs) > idle,
        "an open subscription must hold its server"
    );
    drop(stream);
    tokio::time::timeout(DEADLINE, async {
        while Arc::strong_count(&catalogs) > idle {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("closing the stream must end the subscription");
    server.abort();
}

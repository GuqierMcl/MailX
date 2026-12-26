//! Microsoft Graph body downloads and the connection they share.
use super::*;
use crate::{
    accounts::types::{RouteInput, UpdateAccountRouteRequest},
    graph::tests::create_test_graph_account,
    storage::graph::UID_VALIDITY,
};

/// Every request the server saw, with the number of the connection it came on.
type Requests = Arc<Mutex<Vec<(usize, String)>>>;

struct GraphFixture {
    inner: Fixture,
    requests: Requests,
    server: JoinHandle<()>,
}

impl GraphFixture {
    fn parked(&self) -> bool {
        let flights = self.inner.manager.shared.flights.lock().unwrap();
        flights.idle_http.contains_key(&self.inner.account.id)
    }

    fn has_task(&self) -> bool {
        parked(&self.inner).1
    }

    async fn download(&self, index: usize) {
        assert_ready(&finished(fetch(&self.inner, index)).await.unwrap());
    }

    /// The connections body downloads came on, in order.
    fn connections(&self) -> Vec<usize> {
        let requests = self.requests.lock().unwrap();
        let bodies = requests.iter().filter(|(_, line)| line.contains("$value"));
        bodies.map(|(connection, _)| *connection).collect()
    }
}

impl Drop for GraphFixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// A Graph server that keeps connections open. It closes each one after
/// `requests_per_connection` answers without announcing it.
async fn graph_fixture(messages: usize, requests_per_connection: usize) -> GraphFixture {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = url::Url::parse(&format!("http://{}/v1.0", listener.local_addr().unwrap())).unwrap();
    let requests = Requests::default();
    let seen = requests.clone();
    let server = tokio::spawn(async move {
        let mut open = tokio::task::JoinSet::new();
        for connection in 0.. {
            let (stream, _) = listener.accept().await.unwrap();
            let seen = seen.clone();
            open.spawn(async move {
                let mut stream = BufReader::new(stream);
                for _ in 0..requests_per_connection {
                    let Some(line) = read_request(&mut stream).await else {
                        return;
                    };
                    let body = if line.starts_with("POST /oauth/token ") {
                        br#"{"access_token":"t","token_type":"Bearer","expires_in":3600}"#
                    } else {
                        RAW
                    };
                    seen.lock().unwrap().push((connection, line));
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    let reply = [head.as_bytes(), body].concat();
                    if stream.get_mut().write_all(&reply).await.is_err() {
                        return;
                    }
                }
            });
        }
    });

    let mut inner = fixture(&[]);
    {
        let mut service = inner.service.lock().unwrap();
        let account = create_test_graph_account(&mut service, &base);
        let target = seed_folder(&mut service, &account, messages as u32, UID_VALIDITY);
        let items = (0..messages)
            .map(|index| (format!("item-{index}"), None))
            .collect::<Vec<_>>();
        service.graph_assign(&target, &items).unwrap().unwrap();
        inner.messages = seed_messages(&mut service, &target, &vec![None; messages]);
        inner.account = account;
        inner.target = target;
    }
    GraphFixture {
        inner,
        requests,
        server,
    }
}

/// Reads one request and returns its first line.
async fn read_request(stream: &mut BufReader<tokio::net::TcpStream>) -> Option<String> {
    let mut first = String::new();
    let mut line = String::new();
    let mut length = 0;
    loop {
        line.clear();
        if stream.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if first.is_empty() {
            first.clone_from(&line);
        } else if line == "\r\n" {
            break;
        } else if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    tokio::io::AsyncReadExt::read_exact(stream, &mut body)
        .await
        .ok()?;
    Some(first)
}

#[tokio::test]
async fn graph_downloads_of_one_account_share_a_connection() {
    let fixture = graph_fixture(3, usize::MAX).await;
    for index in 0..3 {
        fixture.download(index).await;
        assert!(fixture.parked() && fixture.has_task());
    }
    let connections = fixture.connections();
    assert_eq!(connections.len(), 3);
    assert!(connections.iter().all(|used| *used == connections[0]));
    assert_eq!(
        reused_downloads(&fixture.inner),
        [(1, false), (1, true), (1, true)]
    );
}

#[tokio::test]
async fn a_graph_connection_the_server_closed_costs_no_attempt() {
    let fixture = graph_fixture(2, 1).await;
    fixture.download(0).await;
    fixture.download(1).await;
    let connections = fixture.connections();
    assert_eq!(connections.len(), 2);
    assert_ne!(connections[0], connections[1]);
    assert_eq!(reused_downloads(&fixture.inner), [(1, false), (1, false)]);
}

#[tokio::test]
async fn warming_opens_a_graph_connection_without_a_request() {
    let fixture = graph_fixture(1, usize::MAX).await;
    begin_warm_for(&fixture.inner, 0).await;
    wait_until(|| fixture.parked()).await;
    assert!(fixture.requests.lock().unwrap().is_empty());
    assert_eq!(state(&fixture.inner, 0), BodyState::Missing);

    // A second hint finds the connection and changes nothing.
    let keeper = |fixture: &GraphFixture| {
        let flights = fixture.inner.manager.shared.flights.lock().unwrap();
        flights.session_tasks[&fixture.inner.account.id].0
    };
    let before = keeper(&fixture);
    begin_warm_for(&fixture.inner, 0).await;
    assert_eq!(keeper(&fixture), before);

    fixture.download(0).await;
    // The warm connection was the first one the server saw.
    assert_eq!(fixture.connections(), [0]);
    assert_eq!(reused_downloads(&fixture.inner), [(1, true)]);
}

#[tokio::test]
async fn a_parked_graph_connection_closes_once_its_idle_lifetime_ends() {
    let fixture = graph_fixture(1, usize::MAX).await;
    set_timing(
        &fixture.inner,
        SessionTiming {
            idle_ttl: Duration::from_millis(50),
            ..SessionTiming::default()
        },
    );
    fixture.download(0).await;
    wait_until(|| !fixture.parked() && !fixture.has_task()).await;
}

#[tokio::test]
async fn account_changes_removal_and_shutdown_close_the_graph_connection() {
    let fixture = graph_fixture(3, usize::MAX).await;
    let (manager, account) = (&fixture.inner.manager, &fixture.inner.account);

    fixture.download(0).await;
    assert!(fixture.parked());
    {
        let mut service = fixture.inner.service.lock().unwrap();
        service
            .update_route(UpdateAccountRouteRequest {
                account_id: account.id.clone(),
                expected_revision: account.revision,
                route: RouteInput::Direct,
            })
            .unwrap();
        manager.restart(&account.id, &mut service).unwrap();
    }
    assert!(!fixture.parked() && !fixture.has_task());

    fixture.download(1).await;
    assert!(fixture.parked());
    manager.retire(&account.id);
    assert!(!fixture.parked() && !fixture.has_task());

    fixture.download(2).await;
    assert!(fixture.parked());
    manager.shutdown();
    assert!(!fixture.parked() && !fixture.has_task());
    assert_eq!(
        reused_downloads(&fixture.inner),
        [(1, false), (1, false), (1, false)]
    );
}

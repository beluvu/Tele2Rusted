use super::*;
use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    response::Response,
};

async fn disk(host: String) -> Arc<dav::Drive> {
    Arc::new(dav::Drive {
        cloud: Arc::new(Cloud::mock().await),
        host,
        auth: "Bearer test".into(),
        version: RwLock::new((Index::new(), 1)),
        readonly: false,
        writer: Mutex::new(()),
        readers: Arc::new(Semaphore::new(4)),
    })
}
async fn request(
    d: &Arc<dav::Drive>,
    method: &str,
    url: &str,
    body: Vec<u8>,
    header: (&str, &str),
) -> Response {
    let r = Request::builder()
        .method(method)
        .uri(url)
        .header("host", &d.host)
        .header("authorization", &d.auth)
        .header(header.0, header.1)
        .body(Body::from(body))
        .unwrap();
    dav::handle(State(d.clone()), r).await.unwrap()
}
#[tokio::test]
async fn drive_roundtrip() -> Result<()> {
    let d = disk("localhost".into()).await;
    let h = ("depth", "1");
    let mut bytes = vec![42; cloud::CHUNK + 2];
    bytes[cloud::CHUNK] = 1;
    assert_eq!(request(&d, "MKCOL", "/dir", vec![], h).await.status(), 201);
    assert_eq!(request(&d, "PUT", "/dir/a", bytes, h).await.status(), 201);
    assert_eq!(
        request(&d, "COPY", "/dir/a", vec![], ("destination", "/b"))
            .await
            .status(),
        201
    );
    assert_eq!(request(&d, "DELETE", "/dir", vec![], h).await.status(), 204);
    let resp = request(
        &d,
        "GET",
        "/b",
        vec![],
        ("range", &format!("bytes={}-", cloud::CHUNK - 1)),
    )
    .await;
    assert_eq!(resp.status(), 206);
    assert_eq!(
        to_bytes(resp.into_body(), 10).await.unwrap().as_ref(),
        &[42, 1, 42]
    );
    assert!(d.cloud.commit(&Index::default(), Some(1)).await.is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "uses the official rclone binary specified by T2R_RCLONE"]
async fn rclone_roundtrip() -> Result<()> {
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let host = socket.local_addr()?.to_string();
    let app = axum::Router::new()
        .fallback(dav::handle)
        .with_state(disk(host.clone()).await);
    let server = tokio::spawn(async move { axum::serve(socket, app).await });
    let exe = PathBuf::from(env::var("T2R_RCLONE")?);
    for args in [
        vec!["mkdir", "t2r:dir"],
        vec!["rcat", "t2r:dir/a.txt"],
        vec!["lsf", "t2r:dir"],
        vec!["moveto", "t2r:dir/a.txt", "t2r:dir/b.txt"],
        vec!["cat", "t2r:dir/b.txt"],
        vec!["deletefile", "t2r:dir/b.txt"],
        vec!["rmdir", "t2r:dir"],
    ] {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut cmd = client(&exe, &host, "test");
        cmd.args([
            "--config",
            "NUL",
            "--retries",
            "1",
            "--low-level-retries",
            "1",
        ])
        .args(&args)
        .stdout(Stdio::piped())
        .stdin(Stdio::piped());
        let mut child = cmd.spawn()?;
        if args[0] == "rcat" {
            child.stdin.take().unwrap().write_all(b"roundtrip").await?;
        }
        let out = child.wait_with_output().await?;
        ensure!(out.status.success(), "{args:?} failed");
        if args[0] == "cat" {
            assert_eq!(out.stdout, b"roundtrip")
        }
        if args[0] == "lsf" {
            assert_eq!(String::from_utf8(out.stdout)?.trim(), "a.txt")
        }
    }
    server.abort();
    Ok(())
}
#[tokio::test]
async fn snapshot_forbids_mutation() {
    let mut d = disk("localhost".into()).await;
    Arc::get_mut(&mut d).unwrap().readonly = true;
    for method in ["PUT", "MOVE", "COPY", "MKCOL", "DELETE"] {
        let r = Request::builder()
            .method(method)
            .uri("/a")
            .header("host", "localhost")
            .header("authorization", "Bearer test")
            .body(Body::empty())
            .unwrap();
        assert_eq!(dav::handle(State(d.clone()), r).await.unwrap_err(), 403);
    }
    assert_eq!(
        request(&d, "PROPFIND", "/", vec![], ("depth", "1"))
            .await
            .status(),
        207
    );
}

use std::{sync::mpsc, time::Duration};

use super::*;

#[test]
fn runtime_cleanup_does_not_wait_for_a_stalled_blocking_task() {
    let executor = Executor::new().unwrap();
    let (entered, running) = mpsc::sync_channel(1);
    let (release, released) = mpsc::channel();
    let (finished, completion) = mpsc::sync_channel(1);
    executor.block_on(async {
        let _task = tokio::task::spawn_blocking(move || {
            let _ = entered.send(());
            let _ = released.recv();
            let _ = finished.send(());
        });
    });
    running.recv_timeout(Duration::from_secs(1)).unwrap();
    let (disposed, disposal) = mpsc::sync_channel(1);
    let cleanup = std::thread::spawn(move || {
        drop(executor);
        let _ = disposed.send(());
    });
    let bounded = disposal.recv_timeout(Duration::from_millis(250));
    let _ = release.send(());
    completion.recv_timeout(Duration::from_secs(1)).unwrap();
    cleanup.join().unwrap();
    bounded.expect("runtime cleanup joined a still-running blocking task");
}

#[test]
fn pooled_http_connection_closed_between_exports_is_replaced() {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let (close, closing) = mpsc::channel();
    let (closed, closure) = mpsc::channel();
    let server = std::thread::spawn(move || {
        for index in 0..2 {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            if index == 0 {
                closing.recv_timeout(Duration::from_secs(2)).unwrap();
                stream.shutdown(Shutdown::Both).unwrap();
                closed.send(()).unwrap();
            }
        }
    });
    let executor = Executor::new().unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let send = || async {
        client
            .post(&endpoint)
            .body(Vec::new())
            .send()
            .await?
            .bytes()
            .await
    };
    executor.block_on(send()).unwrap().unwrap();
    close.send(()).unwrap();
    closure.recv_timeout(Duration::from_secs(2)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let second = executor.block_on(send()).unwrap();
    server.join().unwrap();
    second.expect("an idle connection closed by the collector must be replaced");
}

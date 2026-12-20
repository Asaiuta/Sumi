pub fn serve_http_once(
    status: u16,
    body: &'static str,
) -> (String, std::thread::JoinHandle<Vec<u8>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/fixture", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || respond_http(&listener, status, body));
    (endpoint, server)
}

pub fn respond_http(listener: &std::net::TcpListener, status: u16, body: &str) -> Vec<u8> {
    use std::io::{Read, Write};
    let (mut stream, _) = listener.accept().unwrap();
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    let body_start = loop {
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "incomplete HTTP fixture request");
        request.extend_from_slice(&buffer[..count]);
        if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&request[..body_start]);
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    while request.len() < body_start + content_length {
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "incomplete HTTP fixture body");
        request.extend_from_slice(&buffer[..count]);
    }
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).unwrap();
    request
}

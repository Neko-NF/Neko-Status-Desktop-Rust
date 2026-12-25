//! Closed HTTP/1.1 fixture. No DNS, environment proxy, cookies, redirect handling or retries.
//! A single worker owns both ends. Only short, internally generated messages are exchanged.
use super::{FINGERPRINT, KEY, LOGIN, LOGOUT, Result};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

const HEAD_LIMIT: usize = 4096;
const BODY_LIMIT: usize = 96 * 1024;

pub(super) struct Server<'a> {
    listener: TcpListener,
    origin: SocketAddr,
    stop: &'a AtomicBool,
    instance: &'a str,
    password: &'a str,
    access: String,
    refresh: String,
    logged_in: bool,
}

impl<'a> Server<'a> {
    pub fn new(instance: &'a str, password: &'a str, stop: &'a AtomicBool) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ())?;
        listener.set_nonblocking(true).map_err(|_| ())?;
        let origin = listener.local_addr().map_err(|_| ())?;
        Ok(Self {
            listener,
            origin,
            stop,
            instance,
            password,
            access: Uuid::new_v4().to_string(),
            refresh: Uuid::new_v4().to_string(),
            logged_in: false,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.origin
    }

    pub fn post(&mut self, path: &'static str, bearer: Option<&str>, body: Value) -> Result<Value> {
        let deadline = Deadline {
            start: Instant::now(),
            limit: if path == LOGOUT {
                Duration::from_millis(1200)
            } else {
                Duration::from_secs(8)
            },
            stop: self.stop,
        };
        deadline.check()?;
        // A different connection winning the accept race must never see a request or response.
        let client =
            TcpStream::connect_timeout(&self.origin, deadline.io_limit()?).map_err(|_| ())?;
        let (server, peer) = self.listener.accept().map_err(|_| ())?;
        // Winsock can inherit nonblocking mode from the listening socket.
        server.set_nonblocking(false).map_err(|_| ())?;
        if client.local_addr().map_err(|_| ())? != peer
            || client.peer_addr().map_err(|_| ())? != self.origin
            || server.local_addr().map_err(|_| ())? != self.origin
        {
            return Err(());
        }
        let auth = bearer.map_or_else(String::new, |key| {
            format!("Authorization: Bearer {key}\r\n")
        });
        let request = format!("POST {path} HTTP/1.1\r\nHost: {}\r\n{auth}", self.origin);
        let wire = transfer(&client, &server, &request, body, &deadline)?;
        let expected_auth = if path == KEY {
            format!("Authorization: Bearer {}\r\n", self.access)
        } else {
            String::new()
        };
        let expected = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\n{expected_auth}",
            self.origin
        );
        let body = decode(&wire, &expected)?;
        let reply = self.serve(path, body)?;
        let response = transfer(&server, &client, "HTTP/1.1 200 OK\r\n", reply, &deadline)?;
        let result = decode(&response, "HTTP/1.1 200 OK\r\n")?;
        deadline.check()?;
        Ok(result)
    }

    fn serve(&mut self, path: &str, body: Value) -> Result<Value> {
        match path {
            LOGIN
                if !self.logged_in
                    && body
                        == json!({
                            "username":"Fixture", "password":self.password,
                            "clientInstanceId":self.instance, "clientVersion":env!("CARGO_PKG_VERSION")
                        }) =>
            {
                self.logged_in = true;
                Ok(
                    json!({"success":true, "accessToken":self.access, "refreshToken":self.refresh, "user":{"id":7}}),
                )
            }
            KEY if self.logged_in
                && body
                    == json!({
                        "deviceName":"Fixture", "platform":"Windows", "deviceFingerprint":FINGERPRINT
                    }) =>
            {
                Ok(
                    json!({"success":true, "isExisting":false, "deviceKey":Uuid::new_v4().to_string()}),
                )
            }
            LOGOUT if self.logged_in && body == json!({"refreshToken":self.refresh}) => {
                self.logged_in = false;
                Ok(json!({"success":true}))
            }
            _ => Err(()),
        }
    }
}

struct Deadline<'a> {
    start: Instant,
    limit: Duration,
    stop: &'a AtomicBool,
}

impl Deadline<'_> {
    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) || self.start.elapsed() >= self.limit {
            return Err(());
        }
        Ok(())
    }
    fn io_limit(&self) -> Result<Duration> {
        self.check()?;
        Ok(self
            .limit
            .saturating_sub(self.start.elapsed())
            .min(Duration::from_millis(200)))
    }
}

fn transfer(
    mut source: &TcpStream,
    mut target: &TcpStream,
    prefix: &str,
    body: Value,
    deadline: &Deadline<'_>,
) -> Result<Vec<u8>> {
    let payload = body.to_string();
    let wire = format!(
        "{prefix}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    source
        .set_write_timeout(Some(deadline.io_limit()?))
        .map_err(|_| ())?;
    source.write_all(wire.as_bytes()).map_err(|_| ())?;
    source.shutdown(Shutdown::Write).map_err(|_| ())?;
    target
        .set_read_timeout(Some(deadline.io_limit()?))
        .map_err(|_| ())?;
    let mut buf = Vec::new();
    (&mut target)
        .take((BODY_LIMIT + HEAD_LIMIT + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| ())?;
    deadline.check()?;
    Ok(buf)
}

// Accept only the fixture's framing. In particular neither a different status nor
// additional framing, follow-up responses or a redirect can be taken as success.
fn decode(wire: &[u8], prefix: &str) -> Result<Value> {
    let (head, body) = std::str::from_utf8(wire)
        .map_err(|_| ())?
        .split_once("\r\n\r\n")
        .ok_or(())?;
    if head.len() + 4 > HEAD_LIMIT || body.len() > BODY_LIMIT {
        return Err(());
    }
    let mut fields = head.strip_prefix(prefix).ok_or(())?.split("\r\n");
    let media = fields
        .next()
        .and_then(|v| v.strip_prefix("Content-Type: "))
        .ok_or(())?;
    let length = fields
        .next()
        .and_then(|v| v.strip_prefix("Content-Length: "))
        .ok_or(())?;
    if !media
        .split(';')
        .next()
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
        || length != body.len().to_string()
        || fields.next() != Some("Connection: close")
        || fields.next().is_some()
    {
        return Err(());
    }
    let reply: Value = serde_json::from_str(body).map_err(|_| ())?;
    if !reply.is_object() {
        return Err(());
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_invalid_payloads_and_oversize_responses_are_never_confirmed() {
        let prefix = "HTTP/1.1 200 OK\r\n";
        let packet = |body: &str| {
            format!(
                "{prefix}Content-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let response = packet("{}");
        assert!(decode(response.as_bytes(), prefix).is_ok());
        for bad in [
            response.replace("200 OK", "307 Temporary Redirect"),
            response.replace("application/json", "text/html"),
            response.replace("Length: 2", "Length: 3"),
            packet("[]"),
            packet(&format!("{{\"padding\":\"{}\"}}", "a".repeat(BODY_LIMIT))),
        ] {
            assert!(decode(bad.as_bytes(), prefix).is_err());
        }
        let mut bytes = response.into_bytes();
        *bytes.last_mut().unwrap() = 255;
        assert!(decode(&bytes, prefix).is_err());
        let stop = AtomicBool::new(false);
        assert!(
            Deadline {
                start: Instant::now(),
                limit: Duration::ZERO,
                stop: &stop
            }
            .check()
            .is_err()
        );
    }
}

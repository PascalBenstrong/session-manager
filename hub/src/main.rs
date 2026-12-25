//! The sync hub: a small HTTP server that keeps the data Session Manager syncs between
//! devices on a local network. Run it on one computer; the devices' extensions read and
//! write there, because browsers don't let extensions accept connections.
//!
//! It only ever sees encrypted data. The extension makes three secrets from the sync code:
//! the encryption key, which never leaves the device, and the name ("vault") and password
//! ("token") of the place on the hub where the data is kept. The first write makes a vault.
//!
//! `GET`, `PUT`, `DELETE /v1/<vault>/<name>`, with `Authorization: Bearer <token>`. Writes
//! are conditional (`If-Match: <etag>`, or `If-None-Match: *` for new objects), so two
//! devices can't overwrite each other's changes: the second gets a 412 and merges first.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

const DEFAULT_PORT: u16 = 47615;
/// Anyone on the network can reach the hub, so what it takes in is bounded.
const MAX_BODY: usize = 64 << 20;
const MAX_VAULTS: usize = 16;
const MAX_OBJECTS: usize = 2000;
const MAX_VAULT_BYTES: u64 = 512 << 20;
const MAX_CONNECTIONS: usize = 32;
const MAX_HEADER_BYTES: u64 = 16 << 10;
/// For a whole request, however slowly it comes.
const REQUEST_TIME: Duration = Duration::from_secs(60);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const TOKEN_FILE: &str = ".token";

const HELP: &str = "Session Manager sync hub

Keeps the (encrypted) data that Session Manager syncs between your devices.

Usage: session-manager-hub [--listen ADDRESS[:PORT]] [--data FOLDER]

  --listen   where to listen (default 0.0.0.0:47615: every network this computer is on)
  --data     where to keep the data (default: a folder of your user account)";

struct Options {
    listen: SocketAddr,
    data: PathBuf,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut listen = SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT));
    let mut data = None;
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--listen" => {
                let v = value()?;
                listen = match (v.parse::<SocketAddr>(), v.parse::<IpAddr>()) {
                    (Ok(a), _) => a,
                    (_, Ok(ip)) => (ip, DEFAULT_PORT).into(),
                    _ => return Err(format!("\"{v}\" is not an address (e.g. 0.0.0.0:{DEFAULT_PORT})")),
                };
            }
            "--data" => data = Some(PathBuf::from(value()?)),
            "-h" | "--help" => return Ok(None),
            _ => return Err(format!("unknown option {a}\n\n{HELP}")),
        }
    }
    let data = data.or_else(default_data).ok_or("no home folder found: use --data FOLDER")?;
    Ok(Some(Options { listen, data }))
}

fn default_data() -> Option<PathBuf> {
    let var = |k| env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))
    };
    base.map(|b| b.join("session-manager-hub"))
}

/// This computer's address on the local network (no packet is sent).
fn lan_address() -> Option<IpAddr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified())
}

fn main() {
    let o = match options(env::args().skip(1)) {
        Ok(Some(o)) => o,
        Ok(None) => return println!("{HELP}"),
        Err(e) => fail(&e),
    };
    let store = Store::open(&o.data).unwrap_or_else(|e| fail(&format!("can't use the folder {}: {e}", o.data.display())));
    let listener = TcpListener::bind(o.listen).unwrap_or_else(|e| fail(&format!("can't listen on {}: {e}", o.listen)));
    let at = listener.local_addr().unwrap_or(o.listen);
    let shown = if at.ip().is_unspecified() { lan_address().map_or(at, |ip| (ip, at.port()).into()) } else { at };
    println!("Session Manager sync hub, listening on {at}");
    println!("In the extension (Settings > Sync), use the hub address:  {shown}");
    println!("Data (encrypted by your devices): {}", o.data.display());
    println!("If other devices can't reach it, allow TCP port {} in this computer's firewall.", at.port());
    serve(listener, Arc::new(store));
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    process::exit(1)
}

/// Counts a connection for as long as it's served.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn serve(listener: TcpListener, store: Arc<Store>) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // E.g. out of file handles: don't spin.
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        open.fetch_add(1, Ordering::SeqCst);
        let slot = Slot(open.clone());
        if open.load(Ordering::SeqCst) > MAX_CONNECTIONS {
            continue; // Closed: the extension tries again later.
        }
        let store = store.clone();
        let _ = thread::Builder::new().spawn(move || {
            let _slot = slot;
            let _ = handle(stream, &store);
        });
    }
}

// ---------------------------------------------------------------- HTTP

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq)]
struct Reply {
    status: u16,
    etag: Option<String>,
    body: Vec<u8>,
}

impl Reply {
    fn new(status: u16, text: &str) -> Self {
        Reply { status, etag: None, body: text.as_bytes().to_vec() }
    }
}

/// Reads until a deadline: a client that sends a byte now and then can't hold a slot.
struct Deadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if Instant::now() > self.until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.read(buf)
    }
}

fn handle(stream: TcpStream, store: &Store) -> io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut reader = BufReader::new(Deadline { stream: &stream, until: Instant::now() + REQUEST_TIME });
    let reply = match read_request(&mut reader, store)? {
        Ok(req) => store.answer(&req),
        Err(reply) => reply,
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nCache-Control: no-store\r\nConnection: close\r\n",
        reply.status,
        reason(reply.status),
        reply.body.len()
    );
    if let Some(etag) = &reply.etag {
        head.push_str(&format!("ETag: {etag}\r\n"));
    }
    head.push_str("\r\n");
    let mut out = &stream;
    out.write_all(head.as_bytes())?;
    out.write_all(&reply.body)?;
    out.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        304 => "Not Modified",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        507 => "Insufficient Storage",
        _ => "Internal Server Error",
    }
}

/// Reads a request, or what to answer if it isn't acceptable. The body is only read once
/// the headers are allowed to write.
fn read_request(reader: &mut impl BufRead, store: &Store) -> io::Result<Result<Request, Reply>> {
    let mut head = reader.by_ref().take(MAX_HEADER_BYTES);
    let mut line = |s: &mut String| -> io::Result<()> {
        s.clear();
        head.read_line(s)?;
        if s.ends_with('\n') { Ok(()) } else { Err(io::ErrorKind::InvalidData.into()) }
    };
    let mut s = String::new();
    line(&mut s)?;
    let mut parts = s.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else { return Ok(Err(Reply::new(400, "not an HTTP request"))) };
    let (method, path) = (method.to_string(), path.to_string());
    let mut headers = HashMap::new();
    loop {
        line(&mut s)?;
        let l = s.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let mut req = Request { method, path, headers, body: Vec::new() };
    if req.method == "PUT" {
        let Some(len) = req.headers.get("content-length").and_then(|l| l.parse::<usize>().ok()) else {
            return Ok(Err(Reply::new(411, "a length is needed")));
        };
        if len > MAX_BODY {
            return Ok(Err(Reply::new(413, "too large")));
        }
        if let Err(reply) = store.locate(&req) {
            return Ok(Err(reply));
        }
        // Grows as data comes, not by what the header claims.
        reader.by_ref().take(len as u64).read_to_end(&mut req.body)?;
        if req.body.len() != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(Ok(req))
}

// ---------------------------------------------------------------- storage

/// `<data>/<vault>/<name>`, each a file; `.token` holds the vault's password.
struct Store {
    root: PathBuf,
    /// One request at a time: a write is compared and replaced as one step.
    lock: Mutex<()>,
}

struct Place {
    vault: PathBuf,
    file: PathBuf,
    token: String,
}

fn is_secret(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Also what keeps file names safe: no dots, slashes, or names Windows reserves.
fn is_name(s: &str) -> bool {
    let safe = s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    s == "main" || (s.len() <= 100 && s.starts_with("s-") && safe)
}

/// Compares without telling by the time it takes how much was right.
fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn etag(data: &[u8]) -> String {
    // The data starts with a random number (the encryption's), so equal means unchanged.
    let hash = |seed: u64| data.iter().fold(seed, |h, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3));
    format!("\"{:016x}{:x}\"", hash(0xcbf2_9ce4_8422_2325), data.len())
}

impl Store {
    fn open(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { root: root.to_path_buf(), lock: Mutex::new(()) })
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where a request's object is, if it may be used.
    fn locate(&self, req: &Request) -> Result<Place, Reply> {
        let mut parts = req.path.strip_prefix("/v1/").unwrap_or_default().split('/');
        let (Some(vault), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(Reply::new(404, "this is a Session Manager sync hub"));
        };
        let token = req.headers.get("authorization").and_then(|a| a.strip_prefix("Bearer ")).unwrap_or_default();
        if !is_secret(vault) || !is_name(name) || !is_secret(token) {
            return Err(Reply::new(400, "not a valid request"));
        }
        let vault = self.root.join(vault);
        match fs::read_to_string(vault.join(TOKEN_FILE)) {
            Ok(t) if equal(t.trim(), token) => {}
            Ok(_) => return Err(Reply::new(403, "wrong sync code")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(broken(&e)),
        }
        Ok(Place { file: vault.join(name), vault, token: token.to_string() })
    }

    fn answer(&self, req: &Request) -> Reply {
        let _lock = self.lock();
        let place = match self.locate(req) {
            Ok(p) => p,
            Err(r) => return r,
        };
        let done = match req.method.as_str() {
            "GET" => self.get(req, &place),
            "PUT" => self.put(req, &place),
            "DELETE" => match fs::remove_file(&place.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(Reply::new(200, "")),
            },
            _ => Ok(Reply::new(405, "")),
        };
        done.unwrap_or_else(|e| broken(&e))
    }

    fn get(&self, req: &Request, p: &Place) -> io::Result<Reply> {
        let Some(data) = read(&p.file)? else { return Ok(Reply::new(404, "nothing here yet")) };
        let etag = etag(&data);
        if req.headers.get("if-none-match") == Some(&etag) {
            return Ok(Reply { status: 304, etag: Some(etag), body: Vec::new() });
        }
        Ok(Reply { status: 200, etag: Some(etag), body: data })
    }

    fn put(&self, req: &Request, p: &Place) -> io::Result<Reply> {
        let current = read(&p.file)?;
        let wanted = match (req.headers.get("if-match"), req.headers.get("if-none-match")) {
            (Some(tag), _) => current.as_ref().is_some_and(|c| etag(c) == *tag),
            (None, Some(any)) if any == "*" => current.is_none(),
            _ => return Ok(Reply::new(400, "writes must say what they replace")),
        };
        if !wanted {
            return Ok(Reply::new(412, "changed meanwhile"));
        }
        if !p.vault.join(TOKEN_FILE).exists() {
            if fs::read_dir(&self.root)?.count() >= MAX_VAULTS {
                return Ok(Reply::new(507, "the hub has no room for another sync code: delete old folders in its data folder"));
            }
            fs::create_dir_all(&p.vault)?;
            replace(&p.vault.join(TOKEN_FILE), p.token.as_bytes())?;
        }
        let (mut files, mut bytes) = (0, req.body.len() as u64);
        for f in fs::read_dir(&p.vault)? {
            let f = f?;
            if f.path() != p.file {
                files += 1;
                bytes += f.metadata()?.len();
            }
        }
        if files > MAX_OBJECTS || bytes > MAX_VAULT_BYTES {
            return Ok(Reply::new(507, "too much synced data: delete some snapshots"));
        }
        replace(&p.file, &req.body)?;
        Ok(Reply { status: 200, etag: Some(etag(&req.body)), body: Vec::new() })
    }
}

fn broken(e: &io::Error) -> Reply {
    eprintln!("storage error: {e}");
    Reply::new(500, "the hub can't use its data folder")
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(d) => Ok(Some(d)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Written whole or not at all, also if the computer stops meanwhile.
fn replace(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, removed at the end.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let p = env::temp_dir().join(format!("sm-hub-{}-{name}", process::id()));
            let _ = fs::remove_dir_all(&p);
            Temp(p)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn req(method: &str, vault: char, name: &str, token: char, cond: Option<(&str, &str)>, body: &[u8]) -> Request {
        let hex = |c: char| c.to_string().repeat(64);
        let mut headers = HashMap::from([("authorization".to_string(), format!("Bearer {}", hex(token)))]);
        headers.extend(cond.map(|(k, v)| (k.to_string(), v.to_string())));
        Request { method: method.into(), path: format!("/v1/{}/{name}", hex(vault)), headers, body: body.to_vec() }
    }

    #[test]
    fn writes_are_conditional_and_vaults_are_private() {
        let t = Temp::new("store");
        let s = Store::open(&t.0).unwrap();
        let new = Some(("if-none-match", "*"));
        assert_eq!(s.answer(&req("GET", 'a', "main", '1', None, b"")).status, 404);
        let first = s.answer(&req("PUT", 'a', "main", '1', new, b"one"));
        assert_eq!(first.status, 200);
        let tag = first.etag.unwrap();
        assert_eq!(s.answer(&req("PUT", 'a', "main", '1', new, b"two")).status, 412);
        assert_eq!(s.answer(&req("PUT", 'a', "main", '1', None, b"two")).status, 400);
        assert_eq!(s.answer(&req("GET", 'a', "main", '1', Some(("if-none-match", &tag)), b"")).status, 304);
        for m in ["GET", "PUT", "DELETE"] {
            assert_eq!(s.answer(&req(m, 'a', "main", '2', new, b"x")).status, 403, "{m} with another token");
        }
        let second = s.answer(&req("PUT", 'a', "main", '1', Some(("if-match", &tag)), b"two"));
        assert_eq!(second.status, 200);
        assert_eq!(s.answer(&req("PUT", 'a', "main", '1', Some(("if-match", &tag)), b"three")).status, 412, "an old version");
        // Kept across restarts.
        let s = Store::open(&t.0).unwrap();
        assert_eq!(s.answer(&req("GET", 'a', "main", '1', None, b"")).body, b"two");
        assert_eq!(s.answer(&req("DELETE", 'a', "main", '1', None, b"")).status, 200);
        assert_eq!(s.answer(&req("GET", 'a', "main", '1', None, b"")).status, 404);
    }

    #[test]
    fn only_known_names_reach_the_disk() {
        let t = Temp::new("names");
        let s = Store::open(&t.0).unwrap();
        for name in ["..", ".token", "s-../x", "s-A", "con", "s-a.b", "", "main/x", "main?x", "s-%2e"] {
            let r = s.answer(&req("PUT", 'a', name, '1', Some(("if-none-match", "*")), b"x"));
            assert!(matches!(r.status, 400 | 404), "{name}: {}", r.status);
        }
        assert_eq!(fs::read_dir(&t.0).unwrap().count(), 0);
        for v in "0123456789abcdef".chars() {
            assert_eq!(s.answer(&req("PUT", v, "main", '1', Some(("if-none-match", "*")), b"x")).status, 200);
        }
        let mut one_more = req("PUT", 'a', "main", '1', Some(("if-none-match", "*")), b"x");
        one_more.path = format!("/v1/{}/main", "ab".repeat(32));
        assert_eq!(s.answer(&one_more).status, 507);
    }

    #[test]
    fn speaks_http_and_survives_nonsense() {
        let t = Temp::new("http");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let store = Arc::new(Store::open(&t.0).unwrap());
        thread::spawn(move || serve(listener, store));
        let ask = |text: &str| {
            let mut c = TcpStream::connect(at).unwrap();
            c.write_all(text.as_bytes()).unwrap();
            let _ = c.shutdown(std::net::Shutdown::Write);
            let mut out = String::new();
            let _ = c.read_to_string(&mut out);
            out
        };
        let (vault, token) = ("a".repeat(64), "b".repeat(64));
        let put = |extra: &str, body: &str| {
            ask(&format!("PUT /v1/{vault}/main HTTP/1.1\r\nAuthorization: Bearer {token}\r\nIf-None-Match: *\r\n{extra}\r\n{body}"))
        };
        assert!(put("Content-Length: 99999999999\r\n", "").starts_with("HTTP/1.1 413"));
        assert!(put("", "").starts_with("HTTP/1.1 411"));
        assert_eq!(put("Content-Length: 10\r\n", "short"), "", "cut off: not stored");
        for junk in ["", "\r\n\r\n", "GET\r\n\r\n", "\u{0}\u{1}\u{2}", &"x".repeat(40_000), "GET /../../etc/passwd HTTP/1.1\r\n\r\n"] {
            ask(junk);
        }
        assert!(put("Content-Length: 5\r\n", "hello").starts_with("HTTP/1.1 200"));
        let got = ask(&format!("GET /v1/{vault}/main HTTP/1.1\r\nauthorization: Bearer {token}\r\n\r\n"));
        assert!(got.starts_with("HTTP/1.1 200") && got.contains("ETag: \"") && got.ends_with("\r\n\r\nhello"), "{got}");
    }

    #[test]
    fn reads_options() {
        let parse = |a: &[&str]| options(a.iter().map(|s| s.to_string()));
        assert_eq!(parse(&["--data", "x"]).unwrap().unwrap().listen.port(), DEFAULT_PORT);
        assert_eq!(parse(&["--data", "x", "--listen", "127.0.0.1"]).unwrap().unwrap().listen.to_string(), "127.0.0.1:47615");
        assert_eq!(parse(&["--data", "x", "--listen", "127.0.0.1:0"]).unwrap().unwrap().listen.port(), 0);
        assert!(parse(&["--help"]).unwrap().is_none());
        assert!(parse(&["--listen"]).is_err() && parse(&["--listen", "x"]).is_err() && parse(&["what"]).is_err());
    }
}

//! What Lys downloads for itself, through the network of Chromium, with its proxy and its certificates.
use crate::engine::{on_chromium, text};
use cef::*;
use std::{
    collections::HashMap,
    os::raw::c_int,
    sync::{Mutex, mpsc},
    time::Duration,
};

const USER_AGENT: &str = concat!("Lys/", env!("CARGO_PKG_VERSION"));
/// A server that stays silent for this long is given up.
const SILENCE: Duration = Duration::from_secs(45);
const MOST: usize = 256 << 20;

pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Vec<(&'a str, String)>,
    pub body: Option<Vec<u8>>,
    pub redirects: bool,
}
pub struct Answer {
    pub status: i32,
    pub body: Vec<u8>,
}
enum Step {
    Part(Vec<u8>),
    End(Option<i32>),
}
type Line = mpsc::Sender<Step>;

wrap_urlrequest_client! {
    struct Client {
        line: Line,
    }

    impl UrlrequestClient {
        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let answer = request.and_then(|r| {
                // A redirection that is not followed counts as cancelled, but has its answer.
                let (r, ok) = (r.response()?, r.request_status() == UrlrequestStatus::SUCCESS);
                let status = r.status();
                (ok || (300..400).contains(&status)).then_some(status)
            });
            let _ = self.line.send(Step::End(answer));
        }
        fn on_download_data(&self, _request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            if !data.is_null() {
                let part = unsafe { std::slice::from_raw_parts(data, data_length) };
                let _ = self.line.send(Step::Part(part.into()));
            }
        }
        fn auth_credentials(
            &self,
            _is_proxy: c_int,
            _host: Option<&CefString>,
            _port: c_int,
            _realm: Option<&CefString>,
            _scheme: Option<&CefString>,
            _callback: Option<&mut AuthCallback>,
        ) -> c_int {
            0
        }
    }
}
/// Requests in progress, by number, so that they can be cancelled.
static RUNNING: Mutex<Option<HashMap<u64, Urlrequest>>> = Mutex::new(None);

impl Request<'_> {
    /// Waits for the answer, so it never runs on the thread of Chromium. `progress` gets what was received.
    pub fn send(self, mut progress: impl FnMut(usize)) -> Option<Answer> {
        static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (line, steps) = mpsc::channel();
        let (method, url, body, redirects) = (self.method.to_string(), self.url.to_string(), self.body, self.redirects);
        let headers: Vec<_> = self.headers.into_iter().map(|h| (h.0.to_string(), h.1)).collect();
        on_chromium(move || {
            const SKIP_CACHE: c_int = 1 << 0;
            const STOP_ON_REDIRECT: c_int = 1 << 7;
            let Some(mut r) = request_create() else { return };
            r.set_url(Some(&text(&url)));
            r.set_method(Some(&text(&method)));
            r.set_flags(SKIP_CACHE | if redirects { 0 } else { STOP_ON_REDIRECT });
            r.set_header_by_name(Some(&text("User-Agent")), Some(&text(USER_AGENT)), 1);
            for (name, value) in &headers {
                r.set_header_by_name(Some(&text(name)), Some(&text(value)), 1);
            }
            if let (Some(b), Some(mut data), Some(mut part)) = (body, post_data_create(), post_data_element_create()) {
                part.set_to_bytes(b.len(), b.as_ptr());
                data.add_element(Some(&mut part));
                r.set_post_data(Some(&mut data));
            }
            if let Some(started) = urlrequest_create(Some(&mut r), Some(&mut Client::new(line)), None) {
                RUNNING.lock().unwrap().get_or_insert_default().insert(number, started);
            }
        });
        let mut body = vec![];
        let end = loop {
            match steps.recv_timeout(SILENCE) {
                Ok(Step::Part(p)) if body.len() + p.len() <= MOST => {
                    body.extend(p);
                    progress(body.len());
                }
                Ok(Step::End(end)) => break end,
                _ => break None,
            }
        };
        on_chromium(move || {
            let request = RUNNING.lock().unwrap().as_mut().and_then(|v| v.remove(&number));
            if let Some(r) = request {
                r.cancel();
            }
        });
        end.map(|status| Answer { status, body })
    }
}
/// Downloads an address. Any answer that is not a success gives nothing.
pub fn get(url: &str) -> Option<Answer> {
    get_with(url, vec![], |_| ())
}
pub fn get_with(url: &str, headers: Vec<(&str, String)>, progress: impl FnMut(usize)) -> Option<Answer> {
    let a = Request { method: "GET", url, headers, body: None, redirects: true }.send(progress)?;
    (a.status == 200).then_some(a)
}
/// Downloads to a file.
pub fn save(url: &str, file: &std::path::Path) -> bool {
    get(url).is_some_and(|a| std::fs::write(file, a.body).is_ok())
}

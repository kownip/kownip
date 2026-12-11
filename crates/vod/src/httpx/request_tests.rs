//! What `handle_request` reports: one `OnRequest` event and one request line
//! per request.
use super::*;
use crate::transcode::log::Logger;
use std::sync::{Arc, Mutex};

type Events = Arc<Mutex<Vec<RequestEvent>>>;
type Lines = Arc<Mutex<Vec<(String, String)>>>;

fn engine_over(root: &str) -> (Arc<Engine>, Events, Lines) {
    let source = Arc::new(crate::source::DirSource::new(root.to_string()));
    let mut engine = Engine::new(source, 4000).unwrap();
    let (events, lines) = (Events::default(), Lines::default());
    let sink = lines.clone();
    engine.set_logger(Logger::new(Arc::new(move |level: &str, line: &str| {
        sink.lock().unwrap().push((level.into(), line.into()));
    })));
    let sink = events.clone();
    engine.set_on_request(Arc::new(move |event| {
        sink.lock().unwrap().push(event.clone());
    }));
    (Arc::new(engine), events, lines)
}

fn request(method: &str, path: &str, headers: &[(&str, &str)]) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        headers: headers.iter().copied().collect(),
        ..Default::default()
    }
}

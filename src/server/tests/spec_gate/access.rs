//! Who may call a route: no session is a 401 and a plain user on an
//! administrator's route a 403, as documented, for every route.

use std::collections::BTreeMap;

use http::Method;

use super::{req, Gate, Report, UNKNOWN};
use crate::server::from_app;

pub(super) async fn every_route() -> Report {
    let g = Gate::new().await;
    let levels: BTreeMap<String, &str> = from_app(&g.env.app)
        .await
        .routes_with_levels()
        .into_iter()
        .collect();
    for (method, template) in g.spec.operations() {
        let level = levels.get(&format!("{method} {template}")).copied();
        let method = Method::from_bytes(method.as_bytes()).expect("method");
        let mut request = req(method, template);
        for name in template.split('{').skip(1) {
            let name = name.split('}').next().expect("a parameter");
            request = request.p(name, UNKNOWN);
        }
        if matches!(level, Some("user" | "admin")) {
            g.exec(&request.clone().anon(), 401).await;
        }
        if level == Some("admin") {
            g.exec(&request.viewer(), 403).await;
        }
    }
    g.report()
}

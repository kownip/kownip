use std::collections::HashMap;

use super::*;

/// Names to addresses, for tests; an unknown name does not resolve.
struct Names(HashMap<&'static str, IpAddr>);

#[async_trait::async_trait]
impl Lookup for Names {
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        match self.0.get(host) {
            Some(ip) => Ok(vec![*ip]),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such name",
            )),
        }
    }
}

fn names(pairs: &[(&'static str, &str)]) -> Arc<dyn Lookup> {
    Arc::new(Names(
        pairs
            .iter()
            .map(|(name, ip)| (*name, ip.parse().unwrap()))
            .collect(),
    ))
}

fn loopback() -> Arc<dyn Lookup> {
    names(&[("auth.test", "127.0.0.1"), ("keys.test", "127.0.0.1")])
}

fn get(url: &str) -> http::Request<Vec<u8>> {
    http::Request::get(url).body(Vec::new()).unwrap()
}

async fn fetch(client: &ProviderClient, url: &str) -> Result<http::Response<Vec<u8>>, FetchError> {
    client.send(get(url)).await
}

#[tokio::test]
async fn link_local_address_is_refused_even_for_the_issuer() {
    let metadata = names(&[("auth.test", "169.254.169.254")]);
    let client = ProviderClient::with_lookup("https://auth.test", false, None, metadata).unwrap();
    assert_eq!(
        fetch(&client, "https://auth.test/x").await.unwrap_err(),
        FetchError::RefusedAddress
    );
    let client =
        ProviderClient::with_lookup("https://169.254.169.254", false, None, loopback()).unwrap();
    assert_eq!(
        fetch(&client, "https://169.254.169.254/x")
            .await
            .unwrap_err(),
        FetchError::RefusedAddress
    );
}

#[test]
fn address_classes() {
    for ip in [
        "169.254.169.254",
        "224.0.0.1",
        "255.255.255.255",
        "0.0.0.0",
        "fe80::1",
        "::",
        "::ffff:169.254.1.1",
        // 169.254.169.254 inside the other IPv6 forms that reach IPv4.
        "::ffff:0:a9fe:a9fe",
        "64:ff9b::a9fe:a9fe",
        "2002:a9fe:a9fe::1",
        // Teredo: server 203.0.113.5, client 169.254.169.254 (inverted).
        "2001:0:cb00:7105::5601:5601",
    ] {
        assert!(never(ip.parse().unwrap()), "{ip}");
    }
    for ip in [
        "192.168.1.10",
        "10.0.0.1",
        "100.64.0.1",
        "127.0.0.1",
        "::1",
        "fd00::1",
    ] {
        let ip: IpAddr = ip.parse().unwrap();
        assert!(home_network(ip) && !never(ip), "{ip}");
    }
    assert!(!home_network("203.0.113.5".parse().unwrap()));
}

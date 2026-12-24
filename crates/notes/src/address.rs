use std::net::IpAddr;

use seatmate_store::{Service, Writer};
use url::{Host, Url};

use crate::Error;

/// Where the text of a meeting ends up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    ThisMac,
    /// Another computer in the same network.
    Network,
    Internet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// Without a slash at the end.
    base: String,
    /// Scheme, host and port. A key belongs to one of these.
    pub origin: String,
    pub host: String,
    pub place: Place,
}

impl Address {
    pub fn of(writer: &Writer) -> Result<Self, Error> {
        let bad = |why: &str| Error::Address(format!("the address {why}"));
        let typed = writer.address.trim();
        let complete = typed.contains("://");
        let full = if complete { typed.into() } else { format!("http://{typed}") };
        let url = Url::parse(&full).map_err(|_| bad("is not valid"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(bad("must start with http:// or https://"));
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
            return Err(bad("must not contain a password or a key. Use the key field"));
        }
        let host = url.host().ok_or_else(|| bad("is not valid"))?;
        let mut place = place(&host);
        if place == Place::Internet && !complete {
            return Self::of(&Writer { address: format!("https://{typed}"), ..writer.clone() });
        }
        if place == Place::Internet && url.scheme() == "http" {
            return Err(bad("must start with https://, or others could read along"));
        }
        let mut path = url.path().trim_end_matches('/');
        // People copy the address of one function, or the wrong one of Ollama's two interfaces.
        for end in ["/chat/completions", "/models", "/api/chat", "/api"] {
            path = path.strip_suffix(end).unwrap_or(path);
        }
        let path = match writer.service {
            Service::Ollama => path.strip_suffix("/v1").unwrap_or(path),
            _ if path.is_empty() => "/v1",
            _ => path,
        };
        let mut host = host.to_string();
        // Ollama passes these on to its own computers.
        if writer.service == Service::Ollama && writer.model.ends_with("cloud") {
            (place, host) = (Place::Internet, "ollama.com".into());
        }
        let origin = url.origin().ascii_serialization();
        Ok(Self { base: format!("{origin}{path}"), origin, host, place })
    }

    pub fn at(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// An address of the same server outside its OpenAI part.
    pub fn root(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }
}

fn place(host: &Host<&str>) -> Place {
    let ip = match host {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            return if name == "localhost" || name.ends_with(".localhost") {
                Place::ThisMac
            } else if name.ends_with(".local") || !name.contains('.') {
                Place::Network
            } else {
                Place::Internet
            };
        }
        Host::Ipv4(ip) => IpAddr::V4(*ip),
        Host::Ipv6(ip) => ip.to_ipv4_mapped().map_or(IpAddr::V6(*ip), IpAddr::V4),
    };
    match ip {
        ip if ip.is_loopback() => Place::ThisMac,
        IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() => Place::Network,
        IpAddr::V6(ip) if ip.is_unique_local() || ip.is_unicast_link_local() => Place::Network,
        _ => Place::Internet,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(service: Service, address: &str, model: &str) -> Result<Address, Error> {
        let (address, model) = (address.into(), model.into());
        Address::of(&Writer { service, address, model, automatic: true })
    }

    #[test]
    fn common_ways_to_write_an_address_work() {
        for (service, typed, chat) in [
            (Service::LmStudio, "http://localhost:1234/v1", "http://localhost:1234/v1/x"),
            (Service::LmStudio, " localhost:1234 ", "http://localhost:1234/v1/x"),
            (Service::Ollama, "http://localhost:11434/v1/", "http://localhost:11434/x"),
            (Service::Ollama, "http://localhost:11434/api/chat", "http://localhost:11434/x"),
            (
                Service::Other,
                "https://api.example.com/v1/chat/completions",
                "https://api.example.com/v1/x",
            ),
            (Service::Other, "api.example.com", "https://api.example.com/v1/x"),
            (Service::Other, "https://example.com/openai/v1", "https://example.com/openai/v1/x"),
        ] {
            assert_eq!(address(service, typed, "m").unwrap().at("/x"), chat, "{typed}");
        }
    }

    #[test]
    fn it_knows_where_the_text_goes() {
        for (typed, place) in [
            ("http://localhost:1234", Place::ThisMac),
            ("http://127.0.0.1:1", Place::ThisMac),
            ("http://[::1]:1", Place::ThisMac),
            ("http://[::ffff:127.0.0.1]:1", Place::ThisMac),
            ("http://192.168.1.20:1234", Place::Network),
            ("http://studio.local:1234", Place::Network),
            ("https://localhost.example.com", Place::Internet),
            ("https://127.0.0.1.example.com", Place::Internet),
            ("https://8.8.8.8", Place::Internet),
        ] {
            assert_eq!(address(Service::Other, typed, "m").unwrap().place, place, "{typed}");
        }
        let cloud = address(Service::Ollama, "localhost:11434", "gpt-oss:120b-cloud").unwrap();
        assert_eq!((cloud.place, cloud.host.as_str()), (Place::Internet, "ollama.com"));
    }

    #[test]
    fn unsafe_addresses_are_refused() {
        for typed in [
            "http://api.example.com/v1",
            "https://user:secret@example.com",
            "https://example.com/v1?key=secret",
            "ftp://localhost",
            "file:///etc/passwd",
            "",
        ] {
            let error = address(Service::Other, typed, "m").unwrap_err().to_string();
            assert!(!error.contains("secret"), "{error}");
        }
    }
}

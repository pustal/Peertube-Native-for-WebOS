//! **Instances to suggest** on the first sign-in step: the largest instances in the public
//! directory the PeerTube project runs ([instances.joinpeertube.org](https://instances.joinpeertube.org)),
//! as the web app this one is the native sibling of suggests them, and a short list kept here.
//!
//! The directory is asked for the healthy instances with the most videos of their own
//! (`sort=-totalLocalVideos`, `healthy=true`). Instances that declare themselves adult-only are
//! left out; twice [`COUNT`] are asked for so that [`COUNT`] remain. The request carries nothing
//! about the viewer and no credential: it goes to the directory's host only, over https, through
//! the same unregistered client that probes an address the viewer types
//! (`catalog::Client::peertube_send_elsewhere`).
//!
//! **Kept here** ([`pinned`]): instances always offered, first, whatever the directory answers
//! (merged with its own entry when it lists them, [`merged`]). **When the directory cannot be
//! reached**, [`FALLBACK`] follows them, as the web app falls back to Framatube.
use crate::http::Method;
use crate::jf::auth::AuthError;
use serde_json::Value;

/// How many of the directory's instances are suggested: the web app's number.
pub(crate) const COUNT: usize = 30;

/// The directory's list of instances.
const DIRECTORY: &str = "https://instances.joinpeertube.org/api/v1/instances";

/// An instance suggested on the sign-in screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Suggestion {
    /// Its address as the address field takes it, e.g. `framatube.org`.
    pub host: String,
    /// What it calls itself; the host when the directory gives no name.
    pub name: String,
    /// Its one-line description, `""` without one.
    pub description: String,
    /// How many videos it hosts itself, when known.
    pub videos: Option<u64>,
    /// Its languages, as the directory lists them (`en`, `fr`…), at most three.
    pub languages: Vec<String>,
}

impl Suggestion {
    /// A suggestion kept in this module: its facts are written here, not read from the directory.
    fn kept(host: &str, name: &str, description: &str, languages: &[&str]) -> Self {
        Suggestion {
            host: host.to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
            videos: None,
            languages: languages.iter().map(|l| (*l).to_owned()).collect(),
        }
    }
}

/// Offered first, always, in this order: PeerTube.org, the PeerTube project's own instance, and
/// TROM's (science, technology and nature, in English). The directory lists both, but neither
/// among its largest.
fn pinned() -> Vec<Suggestion> {
    vec![
        Suggestion::kept(
            "peertube.org",
            "PeerTube.org",
            "The official video platform of the PeerTube project.",
            &["fr", "en"],
        ),
        Suggestion::kept(
            "videos.trom.tf",
            "TROM Videos",
            "Science, technology and nature videos, in English.",
            &["en"],
        ),
    ]
}

/// Offered after [`pinned`] when the directory cannot be reached: Framasoft's instance, the web
/// app's own fallback.
fn fallback() -> Vec<Suggestion> {
    vec![Suggestion::kept(
        "framatube.org",
        "Framatube",
        "Run by Framasoft, the makers of PeerTube.",
        &["fr"],
    )]
}

/// The list to show when the directory answered with `listed`: [`pinned`] first (the directory's
/// own facts for a pinned instance it lists, its name and description kept from here), then the
/// rest of `listed` in its order.
pub(crate) fn merged(listed: Vec<Suggestion>) -> Vec<Suggestion> {
    let mut out = pinned();
    for kept in &mut out {
        if let Some(found) = listed.iter().find(|s| s.host.eq_ignore_ascii_case(&kept.host)) {
            kept.videos = found.videos.or(kept.videos);
            if !found.languages.is_empty() {
                kept.languages = found.languages.clone();
            }
        }
    }
    let rest: Vec<Suggestion> = listed
        .into_iter()
        .filter(|s| !out.iter().any(|kept| kept.host.eq_ignore_ascii_case(&s.host)))
        .collect();
    out.extend(rest);
    out
}

/// The list to show when the directory could not be reached: [`pinned`], then [`fallback`].
pub(crate) fn offline() -> Vec<Suggestion> {
    let mut out = pinned();
    let rest: Vec<Suggestion> = fallback().into_iter().filter(|f| !out.iter().any(|p| p.host == f.host)).collect();
    out.extend(rest);
    out
}

/// The directory's page `body` as suggestions: adult-only instances and entries with no host left
/// out, at most [`COUNT`]. `Malformed` when it is not the directory's JSON.
pub(crate) fn parse(body: &[u8]) -> Result<Vec<Suggestion>, AuthError> {
    let page: Value = crate::http::compression::parse(body).map_err(|_| AuthError::Malformed)?;
    let data = page["data"].as_array().ok_or(AuthError::Malformed)?;
    Ok(data
        .iter()
        .filter(|i| i["isNSFW"].as_bool() != Some(true))
        .filter_map(|i| {
            let host = i["host"].as_str()?.trim();
            if host.is_empty() {
                return None;
            }
            let name = i["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(host);
            Some(Suggestion {
                host: host.to_owned(),
                name: name.to_owned(),
                description: i["shortDescription"].as_str().unwrap_or("").trim().to_owned(),
                videos: i["totalLocalVideos"].as_u64(),
                languages: languages_of(&i["languages"]),
            })
        })
        .take(COUNT)
        .collect())
}

/// An instance's languages as the directory lists them, each once (some list one twice), at most
/// three, lower case.
fn languages_of(listed: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for language in listed.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let language = language.trim().to_ascii_lowercase();
        if !language.is_empty() && !out.contains(&language) {
            out.push(language);
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// The directory's URL for the largest healthy instances, twice [`COUNT`] of them.
fn directory_url() -> String {
    let query = super::api::query(&[
        ("start", "0".into()),
        ("count", (COUNT * 2).to_string()),
        ("sort", "-totalLocalVideos".into()),
        ("healthy", "true".into()),
    ]);
    format!("{DIRECTORY}{query}")
}

/// The instances to suggest, from the directory, [`merged`] with the ones kept here. `Unreachable`
/// (or `Malformed`, `Refused`) when the directory could not be read: show [`offline`] then.
/// **Blocking.**
pub(crate) fn suggestions(client_id: &str) -> Result<Vec<Suggestion>, AuthError> {
    let origin = crate::catalog::Origin::parse_server("https://instances.joinpeertube.org").ok_or(AuthError::Malformed)?;
    let client = crate::catalog::unregistered_client(origin, "", client_id);
    let reply = client
        .peertube_send_elsewhere(&directory_url(), Method::Get, &[crate::http::ACCEPT_JSON], None)
        .ok_or(AuthError::Unreachable)?;
    if !reply.ok() {
        return Err(AuthError::Refused(reply.status));
    }
    Ok(merged(parse(&reply.body)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(host: &str, videos: u64) -> Suggestion {
        Suggestion { host: host.into(), name: host.into(), description: String::new(), videos: Some(videos), languages: vec!["en".into()] }
    }

    #[test]
    fn the_directory_page_is_read_adult_instances_left_out() {
        let body = br#"{"total":3,"data":[
            {"host":"big.example","name":"Big","shortDescription":" Lots. ","totalLocalVideos":9000,"languages":["en","EN","fr","de","es"],"isNSFW":false},
            {"host":"adult.example","name":"Adult","totalLocalVideos":5000,"isNSFW":true},
            {"host":"bare.example","name":"","totalLocalVideos":12},
            {"name":"No host"}
        ]}"#;
        let got = parse(body).expect("parses");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], Suggestion {
            host: "big.example".into(),
            name: "Big".into(),
            description: "Lots.".into(),
            videos: Some(9000),
            languages: vec!["en".into(), "fr".into(), "de".into()],
        });
        assert_eq!((got[1].name.as_str(), got[1].description.as_str()), ("bare.example", ""), "no name: the host");
        assert_eq!(parse(b"<html>").unwrap_err(), AuthError::Malformed);
        assert_eq!(parse(br#"{"total":0}"#).unwrap_err(), AuthError::Malformed);
    }

    #[test]
    fn at_most_count_are_kept() {
        let data: Vec<String> = (0..COUNT * 2).map(|i| format!(r#"{{"host":"i{i}.example","name":"I{i}"}}"#)).collect();
        let body = format!(r#"{{"data":[{}]}}"#, data.join(","));
        assert_eq!(parse(body.as_bytes()).unwrap().len(), COUNT);
    }

    #[test]
    fn the_pinned_instances_come_first_and_once_with_the_directorys_count() {
        let got = merged(vec![listed("big.example", 9000), listed("VIDEOS.trom.tf", 3649), listed("small.example", 10)]);
        let hosts: Vec<&str> = got.iter().map(|s| s.host.as_str()).collect();
        assert_eq!(hosts, ["peertube.org", "videos.trom.tf", "big.example", "small.example"]);
        assert_eq!((got[1].name.as_str(), got[1].videos), ("TROM Videos", Some(3649)));
        // Not listed: still first, without a count.
        let got = merged(vec![listed("big.example", 9000)]);
        assert_eq!((got[0].host.as_str(), got[0].videos), ("peertube.org", None));
    }

    #[test]
    fn offline_offers_the_pinned_instance_then_framatube() {
        let hosts: Vec<String> = offline().into_iter().map(|s| s.host).collect();
        assert_eq!(hosts, ["peertube.org", "videos.trom.tf", "framatube.org"]);
    }

    #[test]
    fn the_directory_is_asked_for_twice_count_healthy_by_local_videos() {
        let url = directory_url();
        assert!(url.starts_with("https://instances.joinpeertube.org/api/v1/instances?"), "{url}");
        for part in ["count=60", "sort=-totalLocalVideos", "healthy=true", "start=0"] {
            assert!(url.contains(part), "{url} lacks {part}");
        }
    }
}

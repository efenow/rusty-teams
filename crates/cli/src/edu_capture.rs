//! `teams-probe edu-capture`: after Assignments was opened in the Teams tab, shows how it gets its
//! tokens and which services it calls.
//!
//! Prints Entra client ids and token scopes (Microsoft's, the same in every tenant) and request
//! path templates. Path segments that are not plain API words become `{id}`, query values are
//! dropped, and hosts outside Microsoft's service domains (such as a school's SharePoint host)
//! are only counted. Nothing is sent to any service.

use std::collections::{BTreeMap, BTreeSet};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use session::{App, Request, Scope, Session};
use tokio_tungstenite::tungstenite::Message;

/// Lists the access tokens in Teams web's MSAL cache as "clientId scopes", without secrets or accounts.
const TEAMS_TOKENS_BODY: &str = r#"
const seen = new Set();
for (const entry of entries) {
  if (entry.credentialType !== 'AccessToken') continue;
  const scopes = String(entry.target || '').toLowerCase().split(' ').filter(Boolean).sort().join(' ');
  seen.add(`${entry.clientId} ${scopes}`);
}
return [...seen];
"#;

/// Runs inside an app frame: its resource requests and the MSAL access tokens in its own storage.
const FRAME_SCRIPT: &str = r#"(() => {
  const tokens = [];
  for (const store of [window.localStorage, window.sessionStorage]) {
    try {
      for (let index = 0; index < store.length; index++) {
        let value;
        try { value = JSON.parse(store.getItem(store.key(index))); } catch (error) { continue; }
        if (value && value.credentialType === 'AccessToken') tokens.push(`${value.clientId} ${String(value.target || '').toLowerCase()}`);
      }
    } catch (error) {}
  }
  return {resources: performance.getEntriesByType('resource').map((entry) => entry.name), tokens};
})()"#;

const ASSIGNMENTS_API: &str = "api://8f348934-64be-4bb2-bc16-c54c96789f43";
/// Read-only guesses at the Assignments service, mirroring Graph's education paths.
const SERVICE_GUESSES: [&str; 4] = [
    "https://assignments.onenote.com/api/v1.0/edu/me/assignments",
    "https://assignments.onenote.com/api/v1.0/edu/me/classes",
    "https://assignments.onenote.com/api/v1.0/me/assignments",
    "https://assignments.onenote.com/api/beta/edu/me/assignments",
];

/// Resources the Assignments tab may ask Teams for with Teams SSO.
const SSO_RESOURCES: [&str; 4] = [
    "https://onenote.com",
    "https://assignments.onenote.com",
    "api://assignments.onenote.com/8f348934-64be-4bb2-bc16-c54c96789f43",
    "api://8f348934-64be-4bb2-bc16-c54c96789f43",
];

/// Hosts whose names are Microsoft's own, so printing them reveals nothing about the school.
const SERVICE_SUFFIXES: [&str; 12] = [
    ".onenote.com",
    ".office.com",
    ".office.net",
    ".microsoft.com",
    ".cloud.microsoft",
    ".microsoftonline.com",
    ".static.microsoft",
    ".skype.com",
    ".msecnd.net",
    ".azureedge.net",
    ".live.com",
    ".microsoft",
];

pub async fn run(session: &Session, endpoint: &str) {
    println!("== Tokens Teams web holds (client id, scopes)");
    match session
        .run_with_token(
            App::Teams,
            &Scope::graph(".default"),
            TEAMS_TOKENS_BODY,
            &json!({}),
            false,
        )
        .await
    {
        Ok(Value::Array(lines)) => {
            for line in lines.iter().filter_map(Value::as_str) {
                println!("  {}", scrub_token_line(line));
            }
        }
        Ok(_) => println!("  no list"),
        Err(error) => println!(
            "  failed: {}",
            crate::edu_probe::error_code(&error.to_string())
        ),
    }

    println!("\n== Teams web client token for Assignments resources");
    for resource in SSO_RESOURCES {
        match session
            .access_token(App::Teams, &Scope::new(resource, ".default"), true)
            .await
        {
            Ok(token) => println!(
                "  {resource}: token, scopes {}",
                crate::edu_probe::scopes_of(&token).join(" ")
            ),
            Err(error) => println!(
                "  {resource}: no token: {}",
                crate::edu_probe::error_code(&error.to_string())
            ),
        }
    }

    println!("\n== Assignments service with the Assignments SSO token (guessed paths)");
    let scope = Scope::new(ASSIGNMENTS_API, ".default");
    for url in SERVICE_GUESSES {
        let mut request = Request::get(url);
        request.headers = vec![("Accept".to_owned(), "application/json".to_owned())];
        match session.batch(&[request], &scope).await {
            Ok(responses) => {
                for response in responses {
                    let items = response
                        .body
                        .get("value")
                        .and_then(Value::as_array)
                        .map(Vec::len);
                    let code = response
                        .body
                        .pointer("/error/code")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    println!(
                        "  {}: {} {code} items={}",
                        path_template(url).unwrap_or_default(),
                        response.status,
                        items.map_or("-".to_owned(), |count| count.to_string())
                    );
                }
            }
            Err(error) => println!(
                "  {}: failed: {}",
                path_template(url).unwrap_or_default(),
                crate::edu_probe::error_code(&error.to_string())
            ),
        }
    }

    println!("\n== Frames and pages in the browser");
    let targets = match session::list_targets(endpoint).await {
        Ok(targets) => targets,
        Err(error) => {
            println!(
                "  cannot list targets: {}",
                crate::edu_probe::error_code(&error.to_string())
            );
            return;
        }
    };
    let mut other_hosts = 0;
    for target in &targets {
        let url = target.url.as_str();
        let kind = target.kind.as_str();
        let Some(template) = path_template(url) else {
            other_hosts += 1;
            continue;
        };
        println!("{kind}: {template}");
        if !url.contains("assignments") && !url.contains("onenote") {
            continue;
        }
        let Some(socket) = target.websocket_url.as_deref() else {
            println!("  (no debugger url)");
            continue;
        };
        match evaluate(socket, FRAME_SCRIPT).await {
            Ok(frame) => report_frame(&frame),
            Err(error) => println!("  cannot read frame: {error}"),
        }
    }
    println!("other pages and frames (hosts not shown): {other_hosts}");
}

fn report_frame(frame: &Value) {
    let mut requests: BTreeMap<String, usize> = BTreeMap::new();
    let mut hidden = 0;
    for url in frame
        .get("resources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        match path_template(url) {
            Some(template) if !is_static_asset(&template) => {
                *requests.entry(template).or_default() += 1
            }
            Some(_) => {}
            None => hidden += 1,
        }
    }
    println!(
        "  requests ({} distinct, {hidden} to other hosts):",
        requests.len()
    );
    for (template, count) in requests {
        println!("    {count:>3}x {template}");
    }
    let tokens: BTreeSet<String> = frame
        .get("tokens")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(scrub_token_line)
        .collect();
    println!("  tokens in the frame's own storage: {}", tokens.len());
    for line in tokens {
        println!("    {line}");
    }
}

fn is_static_asset(template: &str) -> bool {
    let path = template.split('?').next().unwrap_or(template);
    [
        ".js", ".css", ".png", ".svg", ".woff", ".woff2", ".ico", ".json", ".gif", ".jpg",
    ]
    .iter()
    .any(|extension| path.ends_with(extension))
}

/// Keeps the client id (a GUID) and scope names that are URLs of Microsoft hosts or plain names.
fn scrub_token_line(line: &str) -> String {
    let mut parts = line.split(' ');
    let client = parts.next().filter(|id| is_guid(id)).unwrap_or("{client}");
    let scopes: Vec<String> = parts
        .map(|scope| {
            if scope.contains("://") {
                // api://host/guid/name or https://host/name
                let (scheme, rest) = scope.split_once("://").unwrap_or_default();
                let mut segments = rest.split('/');
                let host = segments.next().unwrap_or_default();
                let shown_host = if is_service_host(host) || is_guid(host) {
                    host
                } else {
                    "{host}"
                };
                let tail: Vec<&str> = segments
                    .map(|segment| {
                        if is_guid(segment) || is_api_word(segment) {
                            segment
                        } else {
                            "{id}"
                        }
                    })
                    .collect();
                format!("{scheme}://{shown_host}/{}", tail.join("/"))
            } else if is_api_word(scope) {
                scope.to_owned()
            } else {
                "{scope}".to_owned()
            }
        })
        .collect();
    format!("{client} {}", scopes.join(" "))
}

fn is_guid(text: &str) -> bool {
    text.len() == 36
        && text.chars().enumerate().all(|(index, character)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                character == '-'
            } else {
                character.is_ascii_hexdigit()
            }
        })
}

/// Plain API words like `assignments`, `v1.0`, `Files.ReadWrite.All`: letters, dots, dashes, underscores.
fn is_api_word(segment: &str) -> bool {
    let version = segment.strip_prefix('v').is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|character| character.is_ascii_digit() || character == '.')
    });
    version
        || (segment.len() <= 40
            && segment.starts_with(|character: char| character.is_ascii_alphabetic())
            && segment
                .chars()
                .all(|character| character.is_ascii_alphabetic() || "._-".contains(character)))
}

fn is_service_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    !host.contains("sharepoint")
        && !host.contains("-my.")
        && SERVICE_SUFFIXES
            .iter()
            .any(|suffix| host.ends_with(suffix) || host == suffix.trim_start_matches('.'))
}

/// `host/path?names` with ids replaced, or `None` for hosts that may name the school.
fn path_template(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if !is_service_host(host) {
        return None;
    }
    let path: Vec<&str> = parsed
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            if is_api_word(segment) {
                segment
            } else {
                "{id}"
            }
        })
        .collect();
    let names: BTreeSet<String> = parsed
        .query_pairs()
        .map(|(name, _)| name.into_owned())
        .filter(|name| is_api_word(name.trim_start_matches('$')))
        .collect();
    let query = if names.is_empty() {
        String::new()
    } else {
        format!("?{}", names.into_iter().collect::<Vec<_>>().join("&"))
    };
    Some(format!("{host}/{}{query}", path.join("/")))
}

async fn evaluate(socket_url: &str, expression: &str) -> Result<Value, String> {
    let (mut socket, _) = tokio_tungstenite::connect_async(socket_url)
        .await
        .map_err(|error| error.to_string())?;
    let command = json!({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": {"expression": expression, "returnByValue": true},
    });
    socket
        .send(Message::Text(command.to_string().into()))
        .await
        .map_err(|error| error.to_string())?;
    while let Some(message) = socket.next().await {
        let Message::Text(text) = message.map_err(|error| error.to_string())? else {
            continue;
        };
        let reply: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        if reply.get("id") == Some(&json!(1)) {
            return reply
                .pointer("/result/result/value")
                .cloned()
                .ok_or_else(|| "no value".to_owned());
        }
    }
    Err("socket closed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_hide_ids_values_and_school_hosts() {
        assert_eq!(
            path_template("https://assignments.onenote.com/api/v1.0/edu/classes/1a2b3c4d5e6f/assignments?$top=20&token=secret").as_deref(),
            Some("assignments.onenote.com/api/v1.0/edu/classes/{id}/assignments?$top&token")
        );
        assert_eq!(
            path_template("https://graph.microsoft.com/v1.0/drives/b!abc/items/01XYZ:/Essay%20draft.docx:/content").as_deref(),
            Some("graph.microsoft.com/v1.0/drives/{id}/items/{id}/{id}/content")
        );
        assert_eq!(
            path_template("https://contoso.sharepoint.com/sites/Biology/x"),
            None
        );
        assert_eq!(
            path_template("https://contoso-my.sharepoint.com/personal/x"),
            None
        );
        assert_eq!(path_template("https://school.example/api"), None);
    }

    #[test]
    fn token_lines_keep_client_and_microsoft_scopes_only() {
        assert_eq!(
            scrub_token_line(
                "8f348934-64be-4bb2-bc16-c54c96789f43 api://assignments.onenote.com/8f348934-64be-4bb2-bc16-c54c96789f43/access_as_user https://contoso.sharepoint.com/allsites.write user.read"
            ),
            "8f348934-64be-4bb2-bc16-c54c96789f43 api://assignments.onenote.com/8f348934-64be-4bb2-bc16-c54c96789f43/access_as_user https://{host}/allsites.write user.read"
        );
        assert_eq!(scrub_token_line("someone@school.example x"), "{client} x");
    }
}

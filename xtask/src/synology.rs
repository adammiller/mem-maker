//! Recording real Synology Photos responses into test fixtures.
//!
//! The Synology API is unofficial: its parameter names and response shapes differ between DSM
//! builds, and the published notes describe one person's NAS rather than this one. Guessing the
//! shapes would make M3's "rows built from the API match rows built from the files" test measure an
//! assumption, so this records the real thing once and the tests replay it forever after.
//!
//! Everything here is a GET, and it never touches the library: no uploads, no album changes, no
//! deletes. Credentials are read from the environment and scrubbed before anything is written.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::scrub::scrub;

/// Where to record from and what to call the account.
#[derive(Debug, Clone)]
pub struct RecordOpts {
    /// `host:port`, for example `camel.local:5000`.
    pub host: String,
    pub user: String,
    pub password: String,
    /// Use https instead of http.
    pub https: bool,
    pub out: PathBuf,
    /// How many items to keep per listing. Small on purpose: fixtures, not a backup.
    pub limit: usize,
}

/// What was written, for the summary the user reads before committing.
#[derive(Debug, Default)]
pub struct RecordSummary {
    pub files: Vec<PathBuf>,
    pub notes: Vec<String>,
    /// Fields that looked like personal data, so committing is a decision rather than a surprise.
    pub personal_fields: Vec<String>,
}

/// One recorded exchange: what was asked, what came back.
fn write_json(
    out: &Path,
    name: &str,
    request: Value,
    response: &Value,
    summary: &mut RecordSummary,
) -> Result<()> {
    let scrubbed = scrub(response);
    let document = json!({ "request": scrub(&request), "response": scrubbed });
    let path = out.join(format!("{name}.json"));
    std::fs::write(&path, serde_json::to_vec_pretty(&document)?)
        .with_context(|| format!("writing {}", path.display()))?;
    summary.files.push(path);
    Ok(())
}

/// Record everything M3 needs, in the order it needs it.
pub fn record(options: &RecordOpts) -> Result<RecordSummary> {
    let scheme = if options.https { "https" } else { "http" };
    let base = format!("{scheme}://{}/webapi/", options.host);
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .danger_accept_invalid_certs(options.https)
        .build()
        .context("building the HTTP client")?;

    std::fs::create_dir_all(&options.out)
        .with_context(|| format!("creating {}", options.out.display()))?;
    let mut summary = RecordSummary::default();

    // 1. Discovery runs before login and needs no credentials. Its answer decides which versions
    // of everything else are callable on this DSM build.
    let info_request = json!({
        "api": "SYNO.API.Info", "version": 1, "method": "query", "query": "all"
    });
    let info = get(&client, &format!("{base}query.cgi"), &info_request, None)
        .context("asking the NAS which APIs it has")?;
    write_json(&options.out, "info", info_request, &info, &mut summary)?;

    let has_foto = info
        .get("data")
        .and_then(|data| data.get("SYNO.Foto.Browse.Item"))
        .is_some();
    if !has_foto {
        bail!(
            "this NAS does not expose SYNO.Foto.Browse.Item; it is probably DSM 6 (SYNO.FotoStation), \
             which M3 does not cover"
        );
    }

    // 2. Log in. The Photos session type and `format=sid` are what DSM 7 expects.
    let login_request = json!({
        "api": "SYNO.API.Auth", "version": 6, "method": "login",
        "account": options.user, "session": "Photo", "format": "sid"
    });
    let login = get_with_password(
        &client,
        &format!("{base}entry.cgi"),
        &login_request,
        &options.password,
    )
    .context("logging in")?;
    write_json(
        &options.out,
        "auth-login",
        login_request,
        &login,
        &mut summary,
    )?;

    let sid = login
        .get("data")
        .and_then(|data| data.get("sid"))
        .and_then(Value::as_str)
        .context(
            "the login response had no sid; check the account, the password, and whether two-factor \
             authentication is enabled",
        )?
        .to_string();
    let sid = sid.as_str();
    summary
        .notes
        .push("the session id is replaced with \"<sid>\" in every recorded file".to_string());

    // 3. One page of items, personal and shared space.
    let personal = json!({
        "api": "SYNO.Foto.Browse.Item", "version": 2, "method": "list",
        "offset": 0, "limit": options.limit, "additional": "[\"thumbnail\"]"
    });
    // The thumbnail endpoint refuses a request without the item's own cache key
    // (error 120), so the first item's key is kept from the listing.
    let mut first_item: Option<(i64, String, i64)> = None;
    match get(&client, &format!("{base}entry.cgi"), &personal, Some(sid)) {
        Ok(response) => {
            record_personal_fields(&response, &mut summary);
            first_item = thumbnail_key(&response);
            write_json(
                &options.out,
                "browse-item-personal",
                personal,
                &response,
                &mut summary,
            )?;
        }
        Err(error) => summary
            .notes
            .push(format!("personal listing failed: {error:#}")),
    }

    let shared = json!({
        "api": "SYNO.FotoTeam.Browse.Item", "version": 2, "method": "list",
        "offset": 0, "limit": options.limit, "additional": "[\"thumbnail\"]"
    });
    match get(&client, &format!("{base}entry.cgi"), &shared, Some(sid)) {
        Ok(response) => {
            write_json(
                &options.out,
                "browse-item-shared",
                shared,
                &response,
                &mut summary,
            )?;
        }
        Err(error) => summary
            .notes
            .push(format!("shared listing failed: {error:#}")),
    }

    // 3b. The same listing asking for EXIF. The plain listing returns no dimensions, orientation,
    // camera or GPS, so this is the one call that decides whether the API can be a complete
    // metadata source or whether the file index stays the only one.
    let with_exif = json!({
        "api": "SYNO.Foto.Browse.Item", "version": 2, "method": "list",
        "offset": 0, "limit": options.limit, "additional": "[\"thumbnail\",\"exif\"]"
    });
    match get(&client, &format!("{base}entry.cgi"), &with_exif, Some(sid)) {
        Ok(response) => {
            if let Some(item) = response
                .get("data")
                .and_then(|d| d.get("list"))
                .and_then(|l| l.get(0))
            {
                let keys: Vec<&String> = item
                    .as_object()
                    .map(|object| object.keys().collect())
                    .unwrap_or_default();
                summary
                    .notes
                    .push(format!("item keys when asking for exif: {keys:?}"));
            }
            write_json(
                &options.out,
                "browse-item-exif",
                with_exif,
                &response,
                &mut summary,
            )?;
        }
        Err(error) => summary
            .notes
            .push(format!("exif listing failed: {error:#}")),
    }

    // 4. The timeline, which is what the app uses for a date range.
    let timeline = json!({
        "api": "SYNO.Foto.Browse.Timeline", "version": 3, "method": "list",
        "offset": 0, "limit": options.limit
    });
    match get(&client, &format!("{base}entry.cgi"), &timeline, Some(sid)) {
        Ok(response) => {
            write_json(
                &options.out,
                "browse-timeline",
                timeline,
                &response,
                &mut summary,
            )?;
        }
        Err(error) => summary
            .notes
            .push(format!("timeline listing failed: {error:#}")),
    }

    // 5. Albums, so the answer key can be read by name.
    let albums = json!({
        "api": "SYNO.Foto.Browse.Album", "version": 2, "method": "list",
        "offset": 0, "limit": 50
    });
    let mut first_album_id = None;
    match get(&client, &format!("{base}entry.cgi"), &albums, Some(sid)) {
        Ok(response) => {
            first_album_id = response
                .get("data")
                .and_then(|data| data.get("list"))
                .and_then(|list| list.get(0))
                .and_then(|album| album.get("id"))
                .and_then(Value::as_i64);
            summary.personal_fields.push("album names".to_string());
            write_json(
                &options.out,
                "browse-album",
                albums,
                &response,
                &mut summary,
            )?;
        }
        Err(error) => summary
            .notes
            .push(format!("album listing failed: {error:#}")),
    }

    if let Some(album_id) = first_album_id {
        let items = json!({
            "api": "SYNO.Foto.Browse.Item", "version": 2, "method": "list",
            "offset": 0, "limit": options.limit, "album_id": album_id
        });
        match get(&client, &format!("{base}entry.cgi"), &items, Some(sid)) {
            Ok(response) => {
                write_json(
                    &options.out,
                    "browse-album-items",
                    items,
                    &response,
                    &mut summary,
                )?;
            }
            Err(error) => summary.notes.push(format!("album items failed: {error:#}")),
        }
    }

    // 6. One thumbnail per size: the bytes are what a fixture needs, the headers say whether a
    // missing id is a 404 or a JSON error, which is what the fall-through keys on.
    // The thumbnail endpoint rejected both `type=sm` and a bare `size`, so try the plausible
    // shapes once and record all of them. A single run then settles the parameter names instead
    // of one round trip per guess.
    if let Some((id, cache_key, unit_id)) = first_item {
        let mut attempts = Vec::new();
        let mut winner: Option<(String, String)> = None;
        let shapes = [
            ("thumbnail", "sm"),
            ("unit", "sm"),
            ("preview", "sm"),
            ("sm", "sm"),
            ("sm", "240"),
        ];
        for (kind, size) in shapes {
            let params = json!({
                "api": "SYNO.Foto.Thumbnail", "version": 2, "method": "get",
                "id": id, "type": kind, "size": size,
                "cache_key": cache_key, "unit_id": unit_id
            });
            match get_bytes(&client, &format!("{base}entry.cgi"), &params, Some(sid)) {
                Ok((status, content_type, bytes)) => {
                    let is_image = content_type.starts_with("image/");
                    attempts.push(json!({
                        "type": kind, "size": size, "status": status,
                        "content_type": content_type, "bytes": bytes.len(),
                        "body": if is_image { None } else { Some(String::from_utf8_lossy(&bytes).chars().take(200).collect::<String>()) }
                    }));
                    if is_image {
                        winner = Some((kind.to_string(), size.to_string()));
                        break;
                    }
                }
                Err(error) => attempts.push(json!({
                    "type": kind, "size": size, "error": format!("{error:#}")
                })),
            }
        }

        let probe = json!({ "attempts": attempts, "accepted": winner.clone() });
        write_json(
            &options.out,
            "thumbnail-probe",
            json!({ "note": "each attempt, in order, until one returned an image" }),
            &probe,
            &mut summary,
        )?;

        if let Some((kind, size)) = winner {
            summary
                .notes
                .push(format!("thumbnail accepted type={kind} size={size}"));
            for wanted in ["sm", "m", "xl"] {
                let params = json!({
                    "api": "SYNO.Foto.Thumbnail", "version": 2, "method": "get",
                    "id": id, "type": kind, "size": wanted,
                    "cache_key": cache_key, "unit_id": unit_id
                });
                match get_bytes(&client, &format!("{base}entry.cgi"), &params, Some(sid)) {
                    Ok((status, content_type, bytes)) => {
                        let name = format!("thumbnail-{wanted}");
                        std::fs::write(options.out.join(format!("{name}.bin")), &bytes)?;
                        summary.files.push(options.out.join(format!("{name}.bin")));
                        let described = json!({
                            "status": status, "content_type": content_type, "bytes": bytes.len()
                        });
                        write_json(&options.out, &name, params, &described, &mut summary)?;
                        summary.personal_fields.push(format!("{name} image bytes"));
                    }
                    Err(error) => summary
                        .notes
                        .push(format!("thumbnail {wanted} failed: {error:#}")),
                }
            }
        } else {
            summary.notes.push(
                "no thumbnail shape was accepted; the attempts are in thumbnail-probe.json".into(),
            );
        }
    }

    // 7. What an expired session looks like, because every caller has to fall back on it.
    let expired = json!({
        "api": "SYNO.Foto.Browse.Item", "version": 2, "method": "list", "offset": 0, "limit": 1
    });
    match get(
        &client,
        &format!("{base}entry.cgi"),
        &expired,
        Some("expired-session"),
    ) {
        Ok(response) => {
            write_json(
                &options.out,
                "error-bad-sid",
                expired,
                &response,
                &mut summary,
            )?;
        }
        Err(error) => summary
            .notes
            .push(format!("bad-sid probe failed: {error:#}")),
    }

    let logout =
        json!({ "api": "SYNO.API.Auth", "version": 6, "method": "logout", "session": "Photo" });
    if let Err(error) = get(&client, &format!("{base}entry.cgi"), &logout, Some(sid)) {
        summary.notes.push(format!("logout failed: {error:#}"));
    }

    Ok(summary)
}

fn record_personal_fields(response: &Value, summary: &mut RecordSummary) {
    if response
        .get("data")
        .and_then(|data| data.get("list"))
        .is_some()
    {
        summary
            .personal_fields
            .push("file names, folder paths, capture times and GPS coordinates".to_string());
    }
}

/// The id, thumbnail cache key and unit id of the first listed item.
fn thumbnail_key(response: &Value) -> Option<(i64, String, i64)> {
    let item = response.get("data")?.get("list")?.get(0)?;
    let id = item.get("id")?.as_i64()?;
    let thumbnail = item.get("additional")?.get("thumbnail")?;
    let cache_key = thumbnail.get("cache_key")?.as_str()?.to_string();
    let unit_id = thumbnail.get("unit_id")?.as_i64()?;
    Some((id, cache_key, unit_id))
}

fn get(
    client: &reqwest::blocking::Client,
    url: &str,
    params: &Value,
    sid: Option<&str>,
) -> Result<Value> {
    let response = send(client, url, params, sid, None)?;
    let status = response.status();
    let body = response.text().context("reading the response body")?;
    if !status.is_success() {
        bail!("HTTP {status}: {}", truncate(&body));
    }
    serde_json::from_str(&body)
        .with_context(|| format!("parsing the response: {}", truncate(&body)))
}

fn get_bytes(
    client: &reqwest::blocking::Client,
    url: &str,
    params: &Value,
    sid: Option<&str>,
) -> Result<(u16, String, Vec<u8>)> {
    let response = send(client, url, params, sid, None)?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("unknown")
        .to_string();
    let bytes = response.bytes().context("reading bytes")?.to_vec();
    Ok((status, content_type, bytes))
}

fn get_with_password(
    client: &reqwest::blocking::Client,
    url: &str,
    params: &Value,
    password: &str,
) -> Result<Value> {
    let response = send(client, url, params, None, Some(password))?;
    let status = response.status();
    let body = response.text().context("reading the response body")?;
    if !status.is_success() {
        bail!("HTTP {status}: {}", truncate(&body));
    }
    serde_json::from_str(&body)
        .with_context(|| format!("parsing the response: {}", truncate(&body)))
}

fn send(
    client: &reqwest::blocking::Client,
    url: &str,
    params: &Value,
    sid: Option<&str>,
    password: Option<&str>,
) -> Result<reqwest::blocking::Response> {
    let mut query: Vec<(String, String)> = Vec::new();
    if let Some(object) = params.as_object() {
        for (key, value) in object {
            let text = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            query.push((key.clone(), text));
        }
    }
    if let Some(sid) = sid {
        query.push(("_sid".to_string(), sid.to_string()));
    }
    if let Some(password) = password {
        query.push(("passwd".to_string(), password.to_string()));
    }
    client
        .get(url)
        .query(&query)
        .send()
        .with_context(|| format!("calling {url}"))
}

fn truncate(body: &str) -> String {
    let mut out: String = body.chars().take(300).collect();
    if body.chars().count() > 300 {
        out.push('…');
    }
    out
}

/// The file names the recorder writes, for the documentation in fixtures/synology/README.md.
#[must_use]
pub fn manifest() -> BTreeMap<&'static str, &'static str> {
    [
        (
            "info",
            "which APIs this DSM build offers, and at which versions",
        ),
        (
            "auth-login",
            "the login response, with the session id scrubbed",
        ),
        ("browse-item-personal", "one page from the personal space"),
        ("browse-item-shared", "one page from the shared space"),
        ("browse-timeline", "one page of the timeline"),
        ("browse-album", "the album list"),
        ("browse-album-items", "one page of the first album's items"),
        ("thumbnail-sm", "a small thumbnail, bytes and headers"),
        ("thumbnail-m", "a medium thumbnail, bytes and headers"),
        ("thumbnail-xl", "an xl thumbnail, bytes and headers"),
        ("error-bad-sid", "what an expired session looks like"),
    ]
    .into_iter()
    .collect()
}

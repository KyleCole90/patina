//! `CanvasKaltura::ClientV3` (gems/canvas_kaltura): the Kaltura API v3
//! calls Canvas makes, over plain `Net::HTTP` (no CanvasHttp host checks)
//! inside `Canvas.timeout_protection("kaltura")`. `Rails.cache` is the
//! null store in test mode, so `media_sources` is never cached.

use super::media_objects::KalturaConfig;
use crate::api::Fallback;

/// `CanvasKaltura::SessionType`.
#[derive(Clone, Copy)]
pub(crate) enum SessionType {
    User = 0,
    Admin = 2,
}

/// A `node_to_hash` result: each child element's name and text, in order.
pub(crate) type Node = Vec<(String, String)>;

pub(crate) fn get<'a>(n: &'a Node, k: &str) -> Option<&'a str> {
    n.iter().find(|(nk, _)| nk == k).map(|(_, v)| v.as_str())
}

pub(crate) struct Client {
    host: String,
    port: u16,
    use_ssl: bool,
    endpoint: String,
    partner_id: String,
    secret: String,
    user_secret: String,
    pub(crate) ks: Option<String>,
    pool: canvas_db::PgPool,
    test_mode: bool,
    clock: crate::ctx::Clock,
}

/// `URI::DEFAULT_PARSER.escape`: RFC 2396 unsafe bytes become `%XX`.
fn uri_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,[]".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

impl Client {
    /// `ClientV3.new` on a present config.
    pub(crate) fn new(ctx: &crate::ctx::Ctx, cfg: &KalturaConfig) -> Result<Client, Fallback> {
        let domain = cfg.interp("domain")?;
        let (mut host, mut port) = ("www.kaltura.com".to_string(), None);
        if !domain.is_empty() {
            // `config["domain"].split(":")`
            let mut parts = domain.split(':');
            host = parts.next().unwrap_or_default().to_string();
            port = parts.next().map(|p| crate::api::paginate::ruby_to_i(p) as u16);
        }
        let endpoint = match cfg.interp("endpoint")? {
            e if e.is_empty() && !cfg.has("endpoint") => "/api_v3".to_string(),
            e => e,
        };
        let use_ssl = cfg.interp("protocol")? != "http";
        Ok(Client {
            port: port.unwrap_or(if use_ssl { 443 } else { 80 }),
            host,
            use_ssl,
            endpoint,
            partner_id: cfg.interp("partner_id")?,
            secret: cfg.interp("secret_key")?,
            user_secret: cfg.interp("user_secret_key")?,
            ks: None,
            pool: ctx.app.db.default_pool().clone(),
            test_mode: ctx.app.test_mode,
            clock: ctx.clock.clone(),
        })
    }

    fn base(&self) -> String {
        let scheme = if self.use_ssl { "https" } else { "http" };
        format!("{scheme}://{}:{}", self.host, self.port)
    }

    /// `sendRequest`: a GET through `with_timeout_protector`; a skipped or
    /// timed-out call raises `Timeout::Error`.
    async fn send(&self, path: &str) -> Result<crate::canvas_http::HttpFullResponse, Fallback> {
        let url = format!("{}{path}", self.base());
        let res = crate::canvas_http::timeout_protection(&self.pool, "kaltura", self.test_mode, self.clock.clone(), async {
            crate::canvas_http::get_with_headers(&url, &[("Accept", "*/*"), ("User-Agent", "Ruby")]).await
        })
        .await?;
        match res {
            None => Err(Fallback::raised("Timeout::Error", "Timeout::Error".into())),
            Some(Ok(r)) => Ok(r),
            Some(Err(crate::canvas_http::HttpError::OpenTimeout)) => Err(Fallback::raised(
                "Net::OpenTimeout",
                format!("Failed to open TCP connection to {}:{} (execution expired)", self.host, self.port),
            )),
            Some(Err(crate::canvas_http::HttpError::ReadTimeout)) => {
                Err(Fallback::raised("Net::ReadTimeout", "Net::ReadTimeout with #<TCPSocket:(closed)>".into()))
            }
            Some(Err(_)) => Err(Fallback::raised(
                "Errno::ECONNREFUSED",
                format!(
                    "Failed to open TCP connection to {h}:{p} (Connection refused - connect(2) for \"{h}\" port {p})",
                    h = self.host,
                    p = self.port
                ),
            )),
        }
    }

    /// `getRequest`: the first `result` element's XML, or `None` on a 503.
    async fn get_request(&self, service: &str, action: &str, params: &[(&str, Option<String>)]) -> Result<Option<String>, Fallback> {
        let mut q = format!("service={service}&action={action}");
        for (k, v) in params {
            if let Some(v) = v {
                q.push_str(&format!("&{}={}", uri_escape(k), uri_escape(v)));
            }
        }
        let res = self.send(&format!("{}/?{q}", self.endpoint)).await?;
        if res.status == 503 {
            return Ok(None);
        }
        Ok(first_result(&res.body))
    }

    /// `startSession`: the session's `ks`, the `result` element's text.
    pub(crate) async fn start_session(&mut self, kind: SessionType, user_id: Option<&str>) -> Result<Option<String>, Fallback> {
        let secret = match kind {
            SessionType::User => self.user_secret.clone(),
            SessionType::Admin => self.secret.clone(),
        };
        let result = self
            .get_request(
                "session",
                "start",
                &[
                    ("secret", Some(secret)),
                    ("partnerId", Some(self.partner_id.clone())),
                    ("userId", user_id.map(str::to_string)),
                    ("type", Some((kind as i32).to_string())),
                ],
            )
            .await?;
        // `@ks = result.content if result.respond_to? :content`
        if let Some(xml) = result {
            self.ks = Some(content(&xml));
        }
        Ok(self.ks.clone())
    }

    /// `mediaGet`.
    pub(crate) async fn media_get(&self, entry_id: &str) -> Result<Option<Node>, Fallback> {
        let r = self.get_request("media", "get", &[("ks", self.ks.clone()), ("entryId", Some(entry_id.into()))]).await?;
        Ok(r.map(|x| node_to_hash(&x)))
    }

    /// `flavorAssetGetByEntryId`.
    pub(crate) async fn flavor_assets(&self, entry_id: Option<&str>) -> Result<Option<Vec<Node>>, Fallback> {
        let r = self
            .get_request("flavorAsset", "getByEntryId", &[("ks", self.ks.clone()), ("entryId", entry_id.map(str::to_string))])
            .await?;
        Ok(r.map(|x| items(&x)))
    }

    /// `flavorAssetGetDownloadUrl`.
    async fn download_url(&self, asset_id: &str) -> Result<Option<String>, Fallback> {
        let r = self.get_request("flavorAsset", "getDownloadUrl", &[("ks", self.ks.clone()), ("id", Some(asset_id.into()))]).await?;
        Ok(r.map(|x| content(&x)))
    }

    /// `flavorAssetGetPlaylistUrl`: the playlist manifest's first `media` url.
    async fn playlist_url(&self, entry_id: &str, flavor_id: &str) -> Result<Option<String>, Fallback> {
        let res = self.send(&format!("/p/{}/playManifest/entryId/{entry_id}/flavorId/{flavor_id}", self.partner_id)).await?;
        if !(200..300).contains(&res.status) {
            return Ok(None);
        }
        let body = String::from_utf8_lossy(&res.body);
        let Ok(doc) = roxmltree::Document::parse(&body) else { return Ok(None) };
        let media = doc
            .descendants()
            .filter(|n| n.has_tag_name("media"))
            .find(|n| n.ancestors().any(|a| a.has_tag_name("manifest")));
        Ok(media.and_then(|m| m.attribute("url")).map(str::to_string))
    }

    pub(super) async fn create_caption_asset(&self, entry: &str, locale: &str) -> Result<Option<Node>, Fallback> {
        let result = self.get_request("captionAsset", "add", &[
            ("ks", self.ks.clone()), ("entryId", Some(entry.into())), ("captionAsset[languageCode]", Some(locale.into())),
        ]).await?;
        Ok(result.map(|xml| node_to_hash(&xml)))
    }

    pub(super) async fn caption_asset_contents(&self, id: &str) -> Result<Option<String>, Fallback> {
        let result = self.get_request("captionAsset", "serve", &[
            ("ks", self.ks.clone()), ("captionAssetId", Some(id.into())),
        ]).await?;
        Ok(result.map(|xml| crate::routes::modules::cgi_unescape_html(content(&xml).trim())))
    }

    /// `captionAsset list`.
    pub(crate) async fn caption_assets(&self, entry_id: &str) -> Result<Option<Vec<Node>>, Fallback> {
        let r = self
            .get_request("captionAsset", "list", &[("ks", self.ks.clone()), ("filter[entryIdEqual]", Some(entry_id.into()))])
            .await?;
        Ok(r.map(|x| items(&x)))
    }

    /// `media_sources`: each READY flavor with a playable URL and content
    /// type, in `sort_source_list` order.
    pub(crate) async fn media_sources(&mut self, entry: Option<&str>) -> Result<Vec<Node>, Fallback> {
        self.start_session(SessionType::Admin, None).await?;
        let assets = self.flavor_assets(entry).await?;
        let entry_id = entry.unwrap_or_default();
        let mut sources: Vec<(Node, bool)> = Vec::new();
        for asset in assets.unwrap_or_default() {
            if get(&asset, "status") != Some("2") {
                continue;
            }
            const KEYS: [&str; 7] = ["containerFormat", "width", "fileExt", "size", "bitrate", "height", "isOriginal"];
            // `asset.select { |k| keys.member?(k) }` keeps the asset's order
            let mut hash: Node = Vec::new();
            for (k, v) in &asset {
                if KEYS.contains(&k.as_str()) && !hash.iter().any(|(hk, _)| hk == k) {
                    hash.push((k.clone(), v.clone()));
                }
            }
            let id = get(&asset, "id").unwrap_or_default().to_string();
            let mut url = self.playlist_url(entry_id, &id).await?;
            let ext = get(&asset, "fileExt");
            let content_type = match ext {
                Some("mp4") => Some("video/mp4"),
                Some("mp3") => Some("audio/mp3"),
                Some("flv") => Some("video/x-flv"),
                _ => None,
            };
            if content_type.is_some() && url.is_none() {
                url = self.download_url(&id).await?;
            }
            let (Some(url), Some(ct)) = (url.filter(|u| !u.trim().is_empty()), content_type) else {
                continue;
            };
            hash.push(("url".into(), url));
            hash.push(("content_type".into(), ct.into()));
            let warnings = get(&asset, "description").is_some_and(|d| d.contains("warnings"));
            sources.push((hash, warnings));
        }
        Ok(sort_source_list(sources))
    }
}

/// `sort_source_list`.
fn sort_source_list(sources: Vec<(Node, bool)>) -> Vec<Node> {
    let to_i = |n: &Node, k: &str| get(n, k).map_or(0, crate::api::paginate::ruby_to_i);
    let original = sources.iter().find(|(s, _)| to_i(s, "isOriginal") != 0);
    let threshold = original.map_or(0, |(s, _)| to_i(s, "bitrate") * 5);
    let pref = |ext: Option<&str>| match ext {
        Some("mp4") => 0,
        Some("mp3") => 1,
        Some("flv") => 2,
        Some("") => 3,
        _ => 5,
    };
    let mut keyed: Vec<((u8, u8, i32, u8, i64), usize, Node)> = sources
        .into_iter()
        .enumerate()
        .map(|(i, (s, warn))| {
            let orig = get(&s, "isOriginal");
            let key = (
                u8::from(warn || orig != Some("0")),
                u8::from(orig != Some("0")),
                pref(get(&s, "fileExt")),
                u8::from(to_i(&s, "bitrate") >= threshold),
                -to_i(&s, "bitrate"),
            );
            (key, i, s)
        })
        .collect();
    // `sort_by` isn't stable in Ruby, but ties only come from identical keys
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    keyed.into_iter().map(|(_, _, s)| s).collect()
}

/// `Nokogiri::XML(body).css("result").first`, as XML text.
fn first_result(body: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let doc = roxmltree::Document::parse(&text).ok()?;
    let node = doc.descendants().find(|n| n.has_tag_name("result"))?;
    Some(text[node.range()].to_string())
}

/// `node.content`: all descendant text.
fn content(xml: &str) -> String {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return String::new() };
    doc.root_element().descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect()
}

/// `node_to_hash` of the root element.
fn node_to_hash(xml: &str) -> Node {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return Vec::new() };
    hash_of(doc.root_element())
}

fn hash_of(node: roxmltree::Node) -> Node {
    let mut out: Node = Vec::new();
    // `item[child.name.to_sym] = child.content`: a later child wins, in the
    // first one's position; text nodes are named "text"
    for c in node.children() {
        let name = if c.is_element() { c.tag_name().name().to_string() } else if c.is_text() { "text".into() } else { continue };
        let text: String = c.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
        match out.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => slot.1 = text,
            None => out.push((name, text)),
        }
    }
    out
}

/// `result.css("item").map { node_to_hash(it) }`.
fn items(xml: &str) -> Vec<Node> {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return Vec::new() };
    doc.descendants().filter(|n| n.has_tag_name("item")).map(hash_of).collect()
}

/// File downloads check for an XML manifest before the safe-domain redirect.
pub(super) async fn manifest_download(
    call: &crate::api::Call,
    store: &crate::file_store::LocalStore,
    att: &canvas_db::files_store::AttachmentRow,
) -> Result<Option<String>, Fallback> {
    let Some(entry) = att.media_entry_id.as_deref().filter(|s| !s.is_empty() && *s != "maybe") else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(config) = super::kaltura_config(pool).await? else { return Ok(None) };
    if canvas_db::media_objects_rows::find_media_object_by_media_id(pool, entry).await?.is_none() {
        return Ok(None);
    }
    let xml = if let Some(uuid) = &att.instfs_uuid {
        let url = super::instfs_url(call.ctx.app.test_mode, att, uuid, super::InstFsRequest::File { download: false },
            call.ctx.clock.now().timestamp(), 86400, &call.origin, None, None, None, None)?;
        crate::canvas_http::get_with_headers(&url, &[("Range", "bytes=0-4")]).await
            .is_ok_and(|r| r.body == b"<?xml")
    } else if let Some((id, name)) = crate::file_store::resolve_storage_location(pool, att).await? {
        use std::io::Read;
        let mut prefix = [0; 5];
        std::fs::File::open(store.full_filename(id, &name)).and_then(|mut f| f.read_exact(&mut prefix)).is_ok()
            && &prefix == b"<?xml"
    } else { false };
    if !xml { return Ok(None); }
    let mut client = Client::new(&call.ctx, &config)?;
    client.start_session(SessionType::Admin, None).await?;
    let assets = client.flavor_assets(Some(entry)).await?.unwrap_or_default();
    let best = assets.iter().filter(|a| get(a, "status") == Some("2"))
        .min_by_key(|a| std::cmp::Reverse(get(a, "bitrate").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0)));
    let Some(id) = best.and_then(|a| get(a, "id")) else { return Ok(None) };
    Ok(client.download_url(id).await?.map(|mut url| {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("filename=");
        url.push_str(&super::form_pct(att.display_name.as_deref().unwrap_or_default()));
        url
    }))
}

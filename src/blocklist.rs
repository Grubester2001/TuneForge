//! The ad blocker's "With blocklists" mode: block ad and tracker requests
//! using uBlock Origin-style filter lists.
//!
//! ORIGIN: `src/plugins/do-not-track/blocker.ts`. The original downloads an
//! index of list URLs ([`DEFAULT_LISTS_INDEX`]), adds
//! `additionalBlockLists`, builds a Ghostery engine from them, caches it as
//! `tb-engine.bin` (only when there are no additional lists) and blocks
//! matching requests in the browser session.
//!
//! This port uses Brave's `adblock` engine instead of Ghostery's; it reads
//! the same list syntax. main.rs builds the engine on a background thread.
//! On Windows the web view asks [`Blocklist::should_block`] about every
//! request (WebView2's `WebResourceRequested` event, see src/webview.rs).
//! WebKitGTK has no such event; on Linux the lists are converted to WebKit
//! content-blocker rules ([`content_rules`]) that WebKit applies itself.
//!
//! DIFFERENCES:
//! * The cache is rebuilt after [`CACHE_MAX_AGE`]; the original kept it
//!   until the file was deleted, so list updates never arrived.
//! * Scriptlets (`##+js(...)`) are not run. The ones that matter for YouTube
//!   strip ads out of the player data (`json-prune`), which the "In player"
//!   script already does, so main.rs runs it in this mode too.
//! * Element hiding: only the rules for the page's own address (as CSS),
//!   not generic class/id rules.

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The index of default list URLs the original uses (`{"tb": [url, ...]}`).
pub const DEFAULT_LISTS_INDEX: &str =
    "https://raw.githubusercontent.com/organization/tb-list/refs/heads/main/tb.json";

/// File name of the cached WebKit rules, next to the engine cache.
pub const RULES_CACHE_NAME: &str = "tb-rules.json";

/// A cached engine older than this is rebuilt from fresh lists.
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What kind of resource a request loads. Filters can target kinds
/// (e.g. `$script`, `$image`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    /// A page (top-level navigation).
    Document,
    /// A page inside a frame.
    Subdocument,
    /// JavaScript.
    Script,
    /// CSS.
    Stylesheet,
    /// A picture.
    Image,
    /// A web font.
    Font,
    /// Audio or video.
    Media,
    /// `XMLHttpRequest`.
    Xhr,
    /// `fetch()`.
    Fetch,
    /// A WebSocket.
    WebSocket,
    /// `navigator.sendBeacon` / `<a ping>`.
    Ping,
    /// Anything else.
    Other,
}

impl ResourceKind {
    /// The type name the filter engine understands.
    fn as_filter_type(self) -> &'static str {
        match self {
            ResourceKind::Document => "document",
            ResourceKind::Subdocument => "sub_frame",
            ResourceKind::Script => "script",
            ResourceKind::Stylesheet => "stylesheet",
            ResourceKind::Image => "image",
            ResourceKind::Font => "font",
            ResourceKind::Media => "media",
            // The engine treats fetch() like XHR, as uBlock Origin does.
            ResourceKind::Xhr | ResourceKind::Fetch => "xmlhttprequest",
            ResourceKind::WebSocket => "websocket",
            ResourceKind::Ping => "ping",
            ResourceKind::Other => "other",
        }
    }
}

/// Why the engine could not be built.
#[derive(Debug, thiserror::Error)]
pub enum BlocklistError {
    /// A download failed.
    #[error("cannot download {url}: {reason}")]
    Download {
        /// What was downloaded.
        url: String,
        /// Why it failed.
        reason: String,
    },
    /// The list index is not `{"tb": [...]}`.
    #[error("the list index is not valid: {0}")]
    BadIndex(#[source] serde_json::Error),
    /// Not a single list could be loaded.
    #[error("no filter list could be loaded")]
    NoLists,
}

/// Fetches list text. [`HttpFetcher`] in the app, a fake in the tests.
///
/// `Sync` because the lists are downloaded in parallel.
pub trait ListFetcher: Sync {
    /// The body at `url`.
    ///
    /// # Errors
    ///
    /// Returns [`BlocklistError::Download`] when it cannot be fetched.
    fn fetch(&self, url: &str) -> Result<String, BlocklistError>;
}

/// Downloads with the app's shared HTTP client.
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpFetcher;

impl ListFetcher for HttpFetcher {
    fn fetch(&self, url: &str) -> Result<String, BlocklistError> {
        let fail = |reason: String| BlocklistError::Download {
            url: url.to_owned(),
            reason,
        };
        crate::http::AGENT
            .get(url)
            .call()
            .map_err(|e| fail(e.to_string()))?
            .body_mut()
            // Lists can be several MB; ureq's default limit is 10 MB.
            .read_to_string()
            .map_err(|e| fail(e.to_string()))
    }
}

/// Where the lists come from and whether to cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOptions {
    /// URL of the `{"tb": [...]}` index of default lists.
    pub index_url: String,
    /// `additionalBlockLists`.
    pub additional: Vec<String>,
    /// `disableDefaultLists`.
    pub disable_defaults: bool,
    /// Where to cache the engine, if caching is on. Like the original, the
    /// cache is only used when there are no additional lists.
    pub cache_file: Option<PathBuf>,
    /// Also make WebKit content-blocker rules ([`content_rules`]); Linux
    /// blocks requests with them. Cached next to `cache_file` as
    /// [`RULES_CACHE_NAME`].
    pub content_rules: bool,
}

/// What [`load`] built.
#[derive(Debug)]
pub struct Loaded {
    /// The filter engine.
    pub blocklist: Blocklist,
    /// The WebKit rules, if [`LoadOptions::content_rules`] asked for them.
    pub content_rules: Option<ContentRules>,
}

/// WebKit content-blocker rules from [`load`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentRules {
    /// Just converted from freshly downloaded lists.
    Built {
        /// The rules (JSON).
        json: String,
        /// Whether they were also written to the cache.
        cached: bool,
    },
    /// Unchanged since they were cached in this file; whoever compiled them
    /// last time can reuse that.
    Cached(PathBuf),
}

impl ContentRules {
    /// A name for storing the compiled rules. Rules that match the cache
    /// share one name, so [`Self::Cached`] finds what the last
    /// [`Self::Built`] stored; rules from `additionalBlockLists` (never
    /// cached) get another, so they do not replace those.
    pub fn identifier(&self) -> &'static str {
        match self {
            Self::Built { cached: true, .. } | Self::Cached(_) => "tuneforge-blocklist",
            Self::Built { cached: false, .. } => "tuneforge-blocklist-uncached",
        }
    }
}

/// A built filter engine.
pub struct Blocklist {
    engine: Engine,
}

impl std::fmt::Debug for Blocklist {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Blocklist { .. }")
    }
}

#[derive(Deserialize)]
struct ListIndex {
    tb: Vec<String>,
}

impl Blocklist {
    /// Build from the text of filter lists.
    pub fn from_lists<S: AsRef<str>>(lists: &[S]) -> Self {
        Self {
            engine: Engine::new_with_filter_set(filter_set(lists, false)),
        }
    }

    /// Whether a request should be blocked.
    ///
    /// # Arguments
    ///
    /// * `url` - What is requested
    /// * `page_url` - The page making the request (decides first/third party)
    /// * `kind` - What kind of resource it is
    pub fn should_block(&self, url: &str, page_url: &str, kind: ResourceKind) -> bool {
        Request::new(url, page_url, kind.as_filter_type(), "GET")
            .is_ok_and(|request| self.engine.check_network_request(&request).should_block())
    }

    /// CSS hiding the elements the lists hide on `page_url`, if any.
    pub fn hiding_css(&self, page_url: &str) -> Option<String> {
        let resources = self.engine.url_cosmetic_resources(page_url);
        if resources.hide_selectors.is_empty() {
            return None;
        }
        // Sorted, so the CSS is the same on every call (a HashSet has no order).
        let mut selectors: Vec<&str> = resources
            .hide_selectors
            .iter()
            .map(String::as_str)
            .collect();
        selectors.sort_unstable();
        Some(format!("{}{{display:none!important}}", selectors.join(",")))
    }

    /// The engine in its compact binary form, for the cache.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.engine.serialize()
    }

    /// Load an engine saved with [`Self::to_bytes`]. `None` if the data is
    /// corrupt or from an incompatible version.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut engine = Engine::default();
        engine.deserialize(bytes).ok()?;
        Some(Self { engine })
    }
}

/// Whether `file` exists and is younger than [`CACHE_MAX_AGE`].
fn is_fresh(file: &Path) -> bool {
    std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < CACHE_MAX_AGE)
}

/// The list URLs to download.
fn list_urls(
    fetcher: &impl ListFetcher,
    opts: &LoadOptions,
) -> Result<Vec<String>, BlocklistError> {
    let mut urls = if opts.disable_defaults {
        Vec::new()
    } else {
        let index = fetcher.fetch(&opts.index_url)?;
        serde_json::from_str::<ListIndex>(&index)
            .map_err(BlocklistError::BadIndex)?
            .tb
    };
    urls.extend(opts.additional.iter().cloned());
    Ok(urls)
}

/// Build the engine (and with [`LoadOptions::content_rules`] the WebKit
/// rules): from the cache if it is fresh, else by downloading every list
/// (in parallel) and then refreshing the cache. **Blocking**; takes a few
/// seconds without a cache.
///
/// Lists that fail to download are skipped with a warning.
///
/// # Errors
///
/// Returns an error if the index cannot be read, or no list loaded at all.
pub fn load(fetcher: &impl ListFetcher, opts: &LoadOptions) -> Result<Loaded, BlocklistError> {
    let cache = opts
        .cache_file
        .as_deref()
        .filter(|_| opts.additional.is_empty());
    let rules_cache = cache
        .filter(|_| opts.content_rules)
        .map(|file| file.with_file_name(RULES_CACHE_NAME));
    if let Some(file) = cache.filter(|f| is_fresh(f))
        && rules_cache.as_deref().is_none_or(is_fresh)
        && let Some(blocklist) = std::fs::read(file)
            .ok()
            .and_then(|b| Blocklist::from_bytes(&b))
    {
        return Ok(Loaded {
            blocklist,
            content_rules: rules_cache.map(ContentRules::Cached),
        });
    }

    let urls = list_urls(fetcher, opts)?;
    // `thread::scope` lets the download threads borrow `fetcher` and `urls`;
    // all of them are joined before the scope ends. Downloads wait on the
    // network, not the CPU, so one thread each is fine.
    let lists: Vec<String> = std::thread::scope(|scope| {
        let downloads: Vec<_> = urls
            .iter()
            .map(|url| scope.spawn(move || fetcher.fetch(url)))
            .collect();
        downloads
            .into_iter()
            .filter_map(|download| match download.join() {
                Ok(Ok(text)) => Some(text),
                Ok(Err(e)) => {
                    eprintln!("[adblock] skipping a list: {e}");
                    None
                }
                Err(_) => None,
            })
            .collect()
    });
    if lists.is_empty() {
        return Err(BlocklistError::NoLists);
    }

    // Both take a while on big lists and neither needs the other, so the
    // rules are converted on a second thread while this one builds the engine.
    let (blocklist, rules) = std::thread::scope(|scope| {
        let rules = opts
            .content_rules
            .then(|| scope.spawn(|| content_rules(&lists)));
        let blocklist = Blocklist::from_lists(&lists);
        (blocklist, rules.and_then(|thread| thread.join().ok()))
    });
    if let Some(file) = cache {
        write_cache(file, &blocklist.to_bytes());
    }
    if let (Some(file), Some(rules)) = (&rules_cache, &rules) {
        write_cache(file, rules.as_bytes());
    }
    Ok(Loaded {
        blocklist,
        content_rules: rules.map(|json| ContentRules::Built {
            json,
            cached: rules_cache.is_some(),
        }),
    })
}

/// The lists as one filter set; `debug` keeps each filter's text.
fn filter_set<S: AsRef<str>>(lists: &[S], debug: bool) -> FilterSet {
    let mut filters = FilterSet::new(debug);
    for list in lists {
        filters.add_filter_list(list.as_ref().to_owned(), ParseOptions::default());
    }
    filters
}

/// Write a cache file (creating its folder); a failure is only logged.
fn write_cache(file: &Path, bytes: &[u8]) {
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, bytes));
    if let Err(e) = written {
        eprintln!("[adblock] cannot write the cache {}: {e}", file.display());
    }
}

/// Convert filter lists to WebKit content-blocker rules (a JSON array of
/// `{"trigger": ..., "action": ...}`), the form WebKitGTK blocks requests
/// with. Filters WebKit cannot express (scriptlets, some regexes) are left out.
///
/// # Examples
///
/// ```
/// let json = tuneforge::blocklist::content_rules(&["||ads.example^"]);
/// assert!(json.contains("ads"));
/// ```
pub fn content_rules<S: AsRef<str>>(lists: &[S]) -> String {
    // Debug mode keeps each filter's text, which the conversion needs.
    let (rules, _converted) = filter_set(lists, true)
        .into_content_blocking()
        .expect("a FilterSet made in debug mode converts");
    serde_json::to_string(&rules).expect("content-blocking rules serialize to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    const PAGE: &str = "https://music.youtube.com/watch?v=abc";
    const LIST: &str = "\
||doubleclick.net^
||youtube.com/api/stats/ads$xmlhttprequest
/pagead/*$script
music.youtube.com##.ytmusic-mealbar-promo-renderer
@@||doubleclick.net/allowed^
";

    #[test]
    fn blocks_matching_requests_only() {
        let b = Blocklist::from_lists(&[LIST]);
        assert!(b.should_block(
            "https://ad.doubleclick.net/x.js",
            PAGE,
            ResourceKind::Script
        ));
        assert!(b.should_block(
            "https://www.youtube.com/api/stats/ads?ver=2",
            PAGE,
            ResourceKind::Xhr
        ));
        assert!(b.should_block(
            "https://www.youtube.com/api/stats/ads?ver=2",
            PAGE,
            ResourceKind::Fetch
        ));
        // `$xmlhttprequest` only: the same URL as an image passes.
        assert!(!b.should_block(
            "https://www.youtube.com/api/stats/ads?ver=2",
            PAGE,
            ResourceKind::Image
        ));
        // Exception rules win.
        assert!(!b.should_block(
            "https://doubleclick.net/allowed",
            PAGE,
            ResourceKind::Script
        ));
        // The page itself and normal requests load.
        assert!(!b.should_block(PAGE, PAGE, ResourceKind::Document));
        assert!(!b.should_block(
            "https://music.youtube.com/youtubei/v1/next",
            PAGE,
            ResourceKind::Fetch
        ));
        assert!(!b.should_block("not a url", PAGE, ResourceKind::Other));
    }

    #[test]
    fn hiding_css_for_the_page() {
        let b = Blocklist::from_lists(&[LIST]);
        assert_eq!(
            b.hiding_css(PAGE).as_deref(),
            Some(".ytmusic-mealbar-promo-renderer{display:none!important}")
        );
        assert_eq!(b.hiding_css("https://example.com/"), None);
    }

    #[test]
    fn engine_round_trips_through_bytes() {
        let bytes = Blocklist::from_lists(&[LIST]).to_bytes();
        let b = Blocklist::from_bytes(&bytes).expect("valid cache");
        assert!(b.should_block(
            "https://ad.doubleclick.net/x.js",
            PAGE,
            ResourceKind::Script
        ));
        assert!(Blocklist::from_bytes(b"garbage").is_none());
    }

    /// Serves fixed bodies and counts requests.
    struct FakeWeb {
        pages: HashMap<&'static str, &'static str>,
        hits: Mutex<Vec<String>>,
    }

    impl FakeWeb {
        fn new(pages: &[(&'static str, &'static str)]) -> Self {
            Self {
                pages: pages.iter().copied().collect(),
                hits: Mutex::new(Vec::new()),
            }
        }
        fn hits(&self) -> Vec<String> {
            let mut hits = self.hits.lock().expect("lock").clone();
            hits.sort();
            hits
        }
    }

    impl ListFetcher for FakeWeb {
        fn fetch(&self, url: &str) -> Result<String, BlocklistError> {
            self.hits.lock().expect("lock").push(url.to_owned());
            self.pages
                .get(url)
                .map(|body| (*body).to_owned())
                .ok_or_else(|| BlocklistError::Download {
                    url: url.to_owned(),
                    reason: "404".into(),
                })
        }
    }

    fn options(cache_file: Option<PathBuf>) -> LoadOptions {
        LoadOptions {
            index_url: "https://lists/index.json".into(),
            additional: Vec::new(),
            disable_defaults: false,
            cache_file,
            content_rules: false,
        }
    }

    fn web() -> FakeWeb {
        FakeWeb::new(&[
            (
                "https://lists/index.json",
                r#"{"tb":["https://lists/a.txt","https://lists/missing.txt"]}"#,
            ),
            ("https://lists/a.txt", "||doubleclick.net^"),
            ("https://lists/extra.txt", "||ads.example^"),
        ])
    }

    #[test]
    fn loads_default_lists_skipping_failures() {
        let web = web();
        let loaded = load(&web, &options(None)).expect("loads");
        assert!(loaded.content_rules.is_none());
        let b = loaded.blocklist;
        assert!(b.should_block("https://doubleclick.net/", PAGE, ResourceKind::Script));
        assert_eq!(
            web.hits(),
            [
                "https://lists/a.txt",
                "https://lists/index.json",
                "https://lists/missing.txt"
            ]
        );
    }

    #[test]
    fn additional_lists_and_disabled_defaults() {
        let web = web();
        let opts = LoadOptions {
            additional: vec!["https://lists/extra.txt".into()],
            disable_defaults: true,
            ..options(None)
        };
        let b = load(&web, &opts).expect("loads").blocklist;
        assert!(b.should_block("https://ads.example/x", PAGE, ResourceKind::Script));
        assert!(!b.should_block("https://doubleclick.net/", PAGE, ResourceKind::Script));
        assert_eq!(web.hits(), ["https://lists/extra.txt"]);
    }

    #[test]
    fn nothing_loadable_is_an_error() {
        let web = FakeWeb::new(&[(
            "https://lists/index.json",
            r#"{"tb":["https://lists/gone"]}"#,
        )]);
        assert!(matches!(
            load(&web, &options(None)),
            Err(BlocklistError::NoLists)
        ));
        let bad = FakeWeb::new(&[("https://lists/index.json", "not json")]);
        assert!(matches!(
            load(&bad, &options(None)),
            Err(BlocklistError::BadIndex(_))
        ));
    }

    #[test]
    fn fresh_cache_skips_the_network() {
        let dir = std::env::temp_dir().join(format!("tuneforge-blocklist-{}", std::process::id()));
        let cache = dir.join("tb-engine.bin");
        let _ = std::fs::remove_dir_all(&dir);

        load(&web(), &options(Some(cache.clone()))).expect("builds and caches");
        assert!(cache.exists());

        let offline = FakeWeb::new(&[]);
        let b = load(&offline, &options(Some(cache.clone())))
            .expect("from cache")
            .blocklist;
        assert!(b.should_block("https://doubleclick.net/", PAGE, ResourceKind::Script));
        assert!(offline.hits().is_empty());

        // With additional lists the cache is not used (as in the original).
        let with_extra = LoadOptions {
            additional: vec!["https://lists/extra.txt".into()],
            ..options(Some(cache))
        };
        assert!(load(&offline, &with_extra).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_rules_block_and_hide() {
        let json = content_rules(&[LIST]);
        let rules: Vec<serde_json::Value> = serde_json::from_str(&json).expect("JSON array");
        let action = |kind: &str| rules.iter().filter(|r| r["action"]["type"] == kind).count();
        assert!(action("block") >= 3);
        assert_eq!(action("css-display-none"), 1);
        // The exception comes after the rules it overrides.
        let last = rules.last().expect("rules");
        assert_eq!(last["action"]["type"], "ignore-previous-rules");
    }

    #[test]
    fn content_rules_are_cached_with_the_engine() {
        let dir = std::env::temp_dir().join(format!("tuneforge-rules-{}", std::process::id()));
        let cache = dir.join("tb-engine.bin");
        let _ = std::fs::remove_dir_all(&dir);
        let opts = LoadOptions {
            content_rules: true,
            ..options(Some(cache))
        };

        let built = load(&web(), &opts).expect("builds");
        let rules = built.content_rules.expect("rules");
        let ContentRules::Built { json, cached: true } = &rules else {
            panic!("fresh cached rules expected");
        };
        let file = dir.join(RULES_CACHE_NAME);
        assert_eq!(&std::fs::read_to_string(&file).expect("cached"), json);

        let cached = load(&FakeWeb::new(&[]), &opts).expect("from cache");
        let cached = cached.content_rules.expect("rules");
        assert_eq!(cached, ContentRules::Cached(file.clone()));
        assert_eq!(cached.identifier(), rules.identifier());

        // Additional lists are never cached: their rules are stored apart.
        let extra = LoadOptions {
            additional: vec!["https://lists/extra.txt".into()],
            ..opts.clone()
        };
        let uncached = load(&web(), &extra).expect("builds").content_rules;
        let uncached = uncached.expect("rules");
        assert!(matches!(
            uncached,
            ContentRules::Built { cached: false, .. }
        ));
        assert_ne!(uncached.identifier(), rules.identifier());

        // An engine cache without rules (e.g. from an older TuneForge) is rebuilt.
        std::fs::remove_file(&file).expect("remove");
        assert!(load(&FakeWeb::new(&[]), &opts).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

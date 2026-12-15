//! The "Cannot load YouTube Music" page shown when loading fails.
//!
//! ORIGIN: the `did-fail-load` handler in index.ts, which loads
//! `assets/error.html` (here src/offline.html). main.rs shows this page when
//! WebView2 reports that the main page failed to load.

/// Only http(s) pages are worth retrying; anything else (an `about:` or
/// `data:` page, a failed sign-in redirect to an odd scheme) retries the
/// start page instead.
fn retry_target<'a>(failed_url: &'a str, start_url: &'a str) -> &'a str {
    match url::Url::parse(failed_url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => failed_url,
        _ => start_url,
    }
}

/// The page's HTML, with Retry going back to `failed_url` (or `start_url`
/// if that is not a web page).
///
/// The URL is inserted as a JSON string with `<` escaped, so no URL can end
/// the `<script>` element early or inject markup.
///
/// # Examples
///
/// ```
/// let html = tuneforge::offline::page("https://music.youtube.com/watch?v=x", "https://music.youtube.com");
/// assert!(html.contains(r#""https://music.youtube.com/watch?v=x""#));
/// ```
pub fn page(failed_url: &str, start_url: &str) -> String {
    let target = retry_target(failed_url, start_url);
    let literal = serde_json::Value::from(target)
        .to_string()
        .replace('<', "\\u003c");
    include_str!("offline.html").replace("RETRY_URL_JSON", &literal)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "https://music.youtube.com";

    #[test]
    fn retries_the_page_that_failed() {
        let html = page("https://music.youtube.com/playlist?list=PL1", START);
        assert!(
            html.contains(r#"const retryUrl = "https://music.youtube.com/playlist?list=PL1";"#)
        );
        assert!(!html.contains("RETRY_URL_JSON"));
        // Filled in exactly once: only inside the script.
        assert_eq!(html.matches("music.youtube.com/playlist").count(), 1);
    }

    #[test]
    fn non_web_pages_retry_the_start_page() {
        for failed in ["about:blank", "data:text/html,x", "", "not a url"] {
            assert!(
                page(failed, START).contains(r#"const retryUrl = "https://music.youtube.com";"#),
                "{failed}"
            );
        }
    }

    #[test]
    fn a_hostile_url_cannot_break_out_of_the_script() {
        let html = page(r#"https://x.example/</script><script>alert(1)//""#, START);
        // Only the page's own two <script>/</script> tags remain.
        assert_eq!(html.matches("</script>").count(), 1);
        // `<` became the JSON escape \u003c and the quote is escaped.
        assert!(html.contains("\\u003c/script>\\u003cscript>alert(1)//\\\"\""));
    }
}

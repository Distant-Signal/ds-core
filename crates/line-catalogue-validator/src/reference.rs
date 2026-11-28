//! Loading the "source of truth" this validator checks `lines/*.toml`
//! against, for both tiers described in `main.rs`'s module doc:
//! [`ReferenceData::from_vendored_csvs`] (fast, no-secrets tier, reads the
//! checked-in `reference-data/crs-tiploc.csv` / `reference-data/toc-codes.csv`)
//! and [`ReferenceData::fetch_live`] (thorough tier: scrapes
//! railwaycodes.org.uk's CRS pages live, and takes operator codes from the
//! real RDM TOC feed when credentials are available, else from the vendored
//! Knowledgebase `toc-codes.csv`). `crs-tiploc.csv` is a Network Rail
//! CORPUS snapshot and `toc-codes.csv` a Knowledgebase TOC List snapshot
//! (DQ13) -- see `regenerate.rs`.
//!
//! Both tiers build the exact same [`ReferenceData`] shape, so
//! `checks::validate_lines`/`checks::coverage_report` have no idea which
//! tier produced the data they're checking against -- the only thing that
//! differs between "fast" and "thorough" is how this struct gets filled
//! in, matching this crate's whole reason for existing as a two-tier
//! design (see `main.rs`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// Everything this validator needs to know about the outside world:
/// which CRS codes are real, which TIPLOCs each one is known to pair
/// with, a display name for each CRS (informational only -- see
/// `reference-data/line-catalogue-validation.md`'s "What this
/// deliberately does not check" section), and which ATOC operator codes
/// are currently valid.
#[derive(Debug, Default, Clone)]
pub(crate) struct ReferenceData {
    /// CRS -> every TIPLOC seen paired with it. An empty set means the CRS
    /// is known-real but no TIPLOC pairing could be confirmed for it (see
    /// the vendored CSV's provenance doc) -- callers must not treat an
    /// empty set as "this CRS has no valid TIPLOC", only as "this source
    /// can't confirm one either way".
    pub crs_to_tiploc: HashMap<String, HashSet<String>>,
    /// CRS -> a human-readable name, for error messages and the
    /// coverage-gap report only. Never compared against a station's own
    /// inline TOML comment (see the provenance doc).
    pub crs_to_name: HashMap<String, String>,
    /// Every currently-valid ATOC operator code -> operator name.
    pub toc_codes: HashMap<String, String>,
}

impl ReferenceData {
    pub(crate) fn known_crs(&self, crs: &str) -> bool {
        self.crs_to_tiploc.contains_key(crs)
    }

    /// Adds the operator codes in `extra_toc_codes_csv`
    /// (`reference-data/extra-toc-codes.csv`): codes the CIF timetable uses
    /// that the Knowledgebase list (the regenerated `toc-codes.csv`, or the
    /// live feed) does not carry. Applied after either tier loads its list.
    pub(crate) fn add_extra_toc_codes(&mut self, extra_toc_codes_csv: &Path) -> Result<()> {
        let extra = load_toc_codes_csv(extra_toc_codes_csv)?;
        merge_extra_toc_codes(&mut self.toc_codes, extra)
            .with_context(|| format!("applying {}", extra_toc_codes_csv.display()))
    }

    pub(crate) fn known_operator(&self, code: &str) -> bool {
        self.toc_codes.contains_key(code)
    }

    /// `None` means this CRS isn't known at all (a separate, harder
    /// failure -- see `checks::validate_lines`). `Some(true)` means the
    /// given TIPLOC is a confirmed pairing for that CRS, or no TIPLOC
    /// pairing at all could be confirmed for the CRS (see the doc on
    /// `crs_to_tiploc` -- deliberately not treated as a mismatch).
    pub(crate) fn tiploc_matches(&self, crs: &str, tiploc: &str) -> Option<bool> {
        let known = self.crs_to_tiploc.get(crs)?;
        if known.is_empty() {
            return Some(true);
        }
        Some(known.contains(&tiploc.to_ascii_uppercase()))
    }

    /// Loads the fast, no-secrets tier's reference dataset from the two
    /// CSVs vendored in `reference-data/` (see
    /// `reference-data/line-catalogue-validation.md` for exactly how they
    /// were generated and their documented limitations).
    #[expect(
        clippy::items_after_statements,
        reason = "a local type or import sits next to its only use"
    )]
    pub(crate) fn from_vendored_csvs(crs_tiploc_csv: &Path, toc_codes_csv: &Path) -> Result<Self> {
        let mut data = ReferenceData::default();

        #[derive(Deserialize)]
        struct CrsTiplocRow {
            crs: String,
            tiploc: String,
            name: String,
        }
        let mut rdr = csv::Reader::from_path(crs_tiploc_csv)
            .with_context(|| format!("reading {}", crs_tiploc_csv.display()))?;
        for row in rdr.deserialize::<CrsTiplocRow>() {
            let row = row.with_context(|| format!("parsing {}", crs_tiploc_csv.display()))?;
            let crs = row.crs.trim().to_ascii_uppercase();
            data.crs_to_name.entry(crs.clone()).or_insert(row.name);
            let entry = data.crs_to_tiploc.entry(crs).or_default();
            let tiploc = row.tiploc.trim().to_ascii_uppercase();
            if !tiploc.is_empty() {
                entry.insert(tiploc);
            }
        }

        data.toc_codes = load_toc_codes_csv(toc_codes_csv)?;

        Ok(data)
    }

    /// Thorough, live tier. Two halves, from different sources:
    ///
    /// - **CRS/TIPLOC**: re-fetches the 26 railwaycodes.org.uk
    ///   `crs<a-z>.shtm` pages `crs-tiploc.csv` was originally generated
    ///   from (see `reference-data/line-catalogue-validation.md`), applying
    ///   the identical extraction rules documented there. This is the only
    ///   part of the validator that still scrapes that site: nothing this
    ///   project already has rights to covers a CRS/TIPLOC check without a
    ///   credential (the Knowledgebase Stations feed and CORPUS both need a
    ///   registered account, and this app's own `/public/stanox-crs` is not
    ///   reachable from CI -- see that doc's "The live tier" section).
    /// - **Operator codes**: the real RDM Train Operating Company List feed
    ///   (RSPS5050 P-03-00 Rev A §3, the same feed `crates/poller-tocs`
    ///   polls in production) when `rdm_api_key`/`rdm_tocs_base_url` are
    ///   both given; otherwise, or if that fetch fails or comes back empty,
    ///   the vendored `toc_codes_csv` snapshot of that same feed (DQ13). The
    ///   railwaycodes.org.uk operator-codes page is no longer fetched: the
    ///   Knowledgebase snapshot is the list production itself recognises,
    ///   so a live scrape of a community copy was strictly less
    ///   authoritative than the file already in the repo.
    ///
    /// This hits the network 26 times (one per CRS page), plus once more
    /// for the RDM feed if configured, and is deliberately not used by the
    /// fast/CI-blocking tier -- see `main.rs`.
    pub(crate) async fn fetch_live(
        client: &reqwest::Client,
        toc_codes_csv: &Path,
        rdm_api_key: Option<&str>,
        rdm_tocs_base_url: Option<&str>,
    ) -> Result<Self> {
        let mut data = ReferenceData::default();

        for letter in b'a'..=b'z' {
            let letter = letter as char;
            // The only railwaycodes.org.uk fetch left. /attribution credits
            // the site solely because of it (its `railwaycodes` entry):
            // when this scrape is removed, set `railwaycodes` to false in
            // this crate's site-credits.json, and the web app's tests then
            // ask for the credit to go.
            // `tests::site_credits_say_whether_the_live_tier_scrapes_railwaycodes`
            // fails if the file and this scrape drift apart.
            let url = format!("https://www.railwaycodes.org.uk/crs/crs{letter}.shtm");
            let body = fetch_with_identifying_ua(client, &url)
                .await
                .with_context(|| format!("fetching {url}"))?;
            parse_crs_tiploc_page(&body, &mut data).with_context(|| format!("parsing {url}"))?;
        }
        // Second-layer safety net alongside `suspicious_zero_row_match`'s
        // per-page check above: that check only fires when a page's raw
        // HTML still has a `<tr` tag its regex just doesn't match, so a
        // more sweeping markup change (a different row element entirely, a
        // JS-rendered table, an upstream outage serving an unrelated error
        // page for every one of the 26 letters) could still slip past it
        // page-by-page while still leaving the aggregate result empty. A
        // ZERO-CRS result across the ENTIRE alphabet crawl has no
        // legitimate reading -- every letter of the real GB CRS list has at
        // least one station -- so this is unconditionally fatal, not a
        // judgment call the way a single page's row count is.
        if data.crs_to_tiploc.is_empty() {
            bail!(
                "fetched and parsed all 26 crs*.shtm pages successfully but ended up with zero \
                 known CRS codes -- this is never a genuinely empty upstream result (every letter \
                 of the real GB CRS list has at least one station), so this almost certainly means \
                 the site's markup has changed in a way this parser's selectors no longer \
                 recognize at all; refusing to proceed with an empty reference set rather than \
                 pass every lines/*.toml CRS/TIPLOC value as \"unknown\""
            );
        }

        data.toc_codes =
            live_toc_codes(client, toc_codes_csv, rdm_api_key, rdm_tocs_base_url).await?;

        Ok(data)
    }
}

/// Reads a `toc-codes.csv` (`atoc_code,name`, a Knowledgebase TOC List
/// snapshot) into ATOC code (uppercased) -> name. Used by both tiers.
fn load_toc_codes_csv(toc_codes_csv: &Path) -> Result<HashMap<String, String>> {
    #[derive(Deserialize)]
    struct TocRow {
        atoc_code: String,
        name: String,
    }
    let mut out = HashMap::new();
    let mut rdr = csv::Reader::from_path(toc_codes_csv)
        .with_context(|| format!("reading {}", toc_codes_csv.display()))?;
    for row in rdr.deserialize::<TocRow>() {
        let row = row.with_context(|| format!("parsing {}", toc_codes_csv.display()))?;
        out.insert(row.atoc_code.trim().to_ascii_uppercase(), row.name);
    }
    Ok(out)
}

/// Merges the extra operator codes into the Knowledgebase list. A code the
/// list already carries is an error: the row has served its purpose and
/// must be deleted, so the extras file only ever holds real gaps.
fn merge_extra_toc_codes(
    toc_codes: &mut HashMap<String, String>,
    extra: HashMap<String, String>,
) -> Result<()> {
    let mut duplicated: Vec<&String> = extra
        .keys()
        .filter(|c| toc_codes.contains_key(*c))
        .collect();
    duplicated.sort();
    if !duplicated.is_empty() {
        anyhow::bail!(
            "operator code(s) {duplicated:?} are already in the Knowledgebase list: delete \
             them from extra-toc-codes.csv"
        );
    }
    toc_codes.extend(extra);
    Ok(())
}

/// The live tier's operator-code source: the RDM TOC feed when configured
/// and it returns at least one operator, otherwise the vendored
/// Knowledgebase snapshot at `toc_codes_csv` (with a notice on stderr
/// saying which, so a run's output always records where its operator list
/// came from). An empty result from either is fatal: every `operators`
/// value would otherwise fail as "unknown" for a reason that has nothing to
/// do with the line catalogue.
async fn live_toc_codes(
    client: &reqwest::Client,
    toc_codes_csv: &Path,
    rdm_api_key: Option<&str>,
    rdm_tocs_base_url: Option<&str>,
) -> Result<HashMap<String, String>> {
    if let (Some(api_key), Some(base_url)) = (rdm_api_key, rdm_tocs_base_url) {
        match crate::rdm_toc::fetch_rdm_tocs(client, base_url, api_key).await {
            Ok(rdm_tocs) if !rdm_tocs.is_empty() => {
                eprintln!(
                    "operator codes: {} from the live RDM TOC feed",
                    rdm_tocs.len()
                );
                return Ok(rdm_tocs);
            }
            Ok(_) => eprintln!(
                "warning: the RDM TOC feed returned zero operators; falling back to {}",
                toc_codes_csv.display()
            ),
            Err(err) => eprintln!(
                "warning: RDM TOC feed fetch failed ({err:#}); falling back to {}",
                toc_codes_csv.display()
            ),
        }
    }
    let vendored = load_toc_codes_csv(toc_codes_csv)?;
    if vendored.is_empty() {
        bail!(
            "{} has no operator codes -- refusing to proceed with an empty operator-code set",
            toc_codes_csv.display()
        );
    }
    eprintln!(
        "operator codes: {} from the vendored Knowledgebase snapshot {}",
        vendored.len(),
        toc_codes_csv.display()
    );
    Ok(vendored)
}

/// The `User-Agent` the live tier sends to railwaycodes.org.uk's CRS pages
/// (LEG-24):
/// honest and identifying -- this crate's name and version plus the
/// project URL -- instead of the browser-impersonating
/// `"Mozilla/5.0 ..."` string this validator used to send.
pub(crate) const USER_AGENT: &str = ds_runtime::user_agent!();

async fn fetch_with_identifying_ua(client: &reqwest::Client, url: &str) -> Result<String> {
    // railwaycodes.org.uk 403s a request with no `User-Agent` at all
    // (confirmed while building this validator), so one is always sent --
    // but it says who we are rather than pretending to be a browser.
    let resp = client
        .get(url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.text().await?)
}

/// railwaycodes.org.uk annotates individual codes (and location names) with
/// a click-to-open footnote, marked up as a self-contained three-deep span:
///
/// ```text
/// <span class="popup" onclick="popup26()"><span class="popuptext" id="myPopup26"
///   ><span class="close">&#x2716;</span>Original code</span></span>
/// ```
///
/// **This markup MUST be removed before any code token is extracted from a
/// cell**, because the note is free English prose sitting *inside* the same
/// `<td>` as the real code. Merely stripping tags (which is all this parser
/// used to do) leaves the prose behind, and uppercasing it turns ordinary
/// words into things that pass the CRS/TIPLOC token filters --
/// `"Original code"` yields a TIPLOC `CODE`, `"See CRS explanation"` yields
/// CRS codes `SEE` *and* `CRS`, and `"Code not certain; conflicting raw
/// data"` yields a CRS `RAW` that has never been issued to anything. That
/// is not hypothetical: it is exactly how 340 junk rows (and one entirely
/// fabricated CRS code) got into `reference-data/crs-tiploc.csv`; see that
/// file's provenance doc, `reference-data/line-catalogue-validation.md`,
/// under "Where the data comes from".
///
/// This strips only *this* specific popup shape -- an HTML comment
/// (`<!--...-->`) sitting in the same cell is a different markup shape
/// carrying the exact same class of risk (unstripped prose surviving into
/// a code token), and is stripped separately by
/// [`extract_shape_valid_tokens`], the same way the (since removed)
/// operator-codes page parser already stripped comments before this fix.
///
/// The tail is `</span>\s*</span>`, not the stricter `</span></span>` this
/// function shipped with initially: that stricter form silently strips
/// nothing at all the moment the site ever emits so much as a newline
/// between the two closing tags, which is indistinguishable from "no
/// popups on this page" -- a silent regression back to exactly the bug
/// described above, with no signal it happened. The self-check below is
/// the other half of that guard: even with the tolerant tail, some future
/// markup shape (a differently-nested popup, or a single-`<span>` popup)
/// could still slip past unstripped, so this function refuses to return
/// success in that case -- see its `bail!` below -- rather than silently
/// handing prose-contaminated text back to a caller that has no way to
/// know stripping failed.
fn strip_popups(popup_re: &regex::Regex, cell: &str) -> Result<String> {
    let stripped = popup_re.replace_all(cell, " ").into_owned();
    if stripped.contains(r#"class="popup""#) {
        bail!(
            "popup markup survived stripping -- the site's markup shape has drifted from what \
             `strip_popups`'s regex expects, so this cell may still carry footnote prose that \
             would otherwise be silently scraped as a fabricated code; refusing to proceed \
             rather than risk that. Cell after the failed strip attempt: {stripped:?}"
        );
    }
    Ok(stripped)
}

/// Strips popup footnote markup ([`strip_popups`]) and HTML comments from
/// `cell`, strips remaining tags, then keeps only whitespace-separated
/// tokens that already match `shape_re` **in their original case** -- the
/// shape check runs *before* uppercasing, not after.
///
/// That ordering is the fix for the second instance of this morning's bug
/// class: a leftover word from unstripped prose (an HTML comment's "see
/// note", a popup's "now closed", ...) is lowercase in the source markup,
/// so checking it against an uppercase-only shape pattern (`^[A-Z]{3}$` for
/// a CRS, `^[A-Z]{2}$` for a TOC code) rejects it outright. Only *after* a
/// token has already proven itself shape-valid is it uppercased -- which is
/// a no-op for every real code, since railwaycodes.org.uk always renders
/// genuine codes in uppercase in its own markup already. Filtering after
/// uppercasing (the old order) is what let `<!-- see note -->` mint a
/// fabricated CRS `SEE`: uppercasing turned "see" into "SEE" *before* the
/// shape check ran, and "SEE" passes `^[A-Z]{3}$` same as a real code would.
fn extract_shape_valid_tokens(
    popup_re: &regex::Regex,
    comment_re: &regex::Regex,
    tag_re: &regex::Regex,
    shape_re: &regex::Regex,
    cell: &str,
) -> Result<Vec<String>> {
    let no_popups = strip_popups(popup_re, cell)?;
    let no_comments = comment_re.replace_all(&no_popups, " ");
    let no_tags = tag_re.replace_all(&no_comments, " ");
    // HTML entities (`&amp;`, `&nbsp;`, numeric refs like `&#x2716;`, ...)
    // must be decoded BEFORE the whitespace split below, not left as raw
    // markup: an entity that renders as whitespace once decoded (`&nbsp;`
    // is the realistic case here -- railwaycodes.org.uk uses it to join
    // adjacent codes/notes in a cell) is NOT whitespace to `split_whitespace`
    // while it's still the six literal characters `&nbsp;`, so two distinct
    // codes either side of it merge into one oversized token that fails
    // `shape_re` and is silently dropped -- a real code read as "unknown"
    // for a reason that has nothing to do with whether it's actually valid.
    // Decoding first turns that back into a real space and restores the
    // normal one-token-per-code split. Uses `quick_xml::escape::unescape`
    // (this crate's existing `quick-xml` dependency, `escape-html` feature
    // enabled for the full HTML5 entity table, not just XML's five) rather
    // than hand-rolling a second decoder alongside `clean_html_text`'s
    // existing ad hoc `&amp;`/`&nbsp;`/`&#x2716;` replacements -- that
    // function's cell (the location name) is separate from the code cells
    // this one handles, but there is no reason for the two to disagree on
    // what an entity decodes to.
    let decoded = match quick_xml::escape::unescape(&no_tags) {
        Ok(decoded) => decoded,
        Err(err) => {
            // A bare, syntactically-invalid `&` (ordinary running prose,
            // not a real entity) is common enough in scraped HTML that
            // failing this whole cell over it would trade one bug for a
            // worse one. Fall back to the undecoded text instead: any
            // entity this cell actually contained then just fails its shape
            // check exactly as it did before this fix (never silently
            // becomes a different, malformed code), so this fallback can
            // only ever be as strict as pre-fix behavior, never wrong in a
            // new way.
            eprintln!(
                "warning: HTML-entity decoding failed for a code cell ({err}); falling back to \
                 undecoded text for this cell"
            );
            std::borrow::Cow::Borrowed(no_tags.as_ref())
        }
    };
    Ok(decoded
        .split_whitespace()
        .filter(|t| shape_re.is_match(t))
        .map(str::to_ascii_uppercase)
        .collect())
}

/// Returns `Some(<diagnostic>)` when `html` contains at least one raw `<tr`
/// opening tag but `matched_rows` (the caller's own `row_re.captures_iter`
/// count for this same `html`) is zero -- i.e. the row-matching regex's
/// literal, attribute-less `<tr>` pattern stopped matching this page's
/// actual row markup (e.g. a restyle that added a class/id/other attribute:
/// `<tr class="odd">`). Before this check, that exact failure mode was
/// silent: every CRS/TIPLOC/TOC code that would have come from this page
/// simply never gets inserted, reading downstream as "not found" --
/// indistinguishable from every one of them having genuinely been removed
/// from the source. A page with no `<tr` tag at all is deliberately NOT
/// flagged here (returns `None`): that's a different, more ambiguous case
/// (an upstream outage's error page, a genuinely row-less page) this
/// specific check isn't meant to diagnose -- callers still catch a total,
/// cross-page zero result as fatal regardless (see `fetch_live`'s own
/// empty-aggregate checks).
fn suspicious_zero_row_match(html: &str, matched_rows: usize) -> Option<String> {
    if matched_rows > 0 || !html.contains("<tr") {
        return None;
    }
    Some(
        "matched zero <tr>...</tr> rows even though the page's raw HTML contains at least one \
         <tr tag -- this looks like the site changed its row markup (e.g. added a class or other \
         attribute, <tr class=\"...\">), which this parser's literal `<tr>` pattern no longer \
         matches"
            .to_string(),
    )
}

/// Extraction rules mirrored exactly from
/// `reference-data/line-catalogue-validation.md`'s "Where the data comes
/// from" section -- keep the two in sync if either changes.
#[expect(
    clippy::unwrap_used,
    reason = "constant regex literals, compiled by the tests"
)]
fn parse_crs_tiploc_page(html: &str, data: &mut ReferenceData) -> Result<()> {
    let row_re = regex::Regex::new(r"(?s)<tr>(.*?)</tr>").unwrap();
    let cell_re = regex::Regex::new(r"(?s)<td[^>]*>(.*?)</td>").unwrap();
    let tag_re = regex::Regex::new(r"<[^>]+>").unwrap();
    let comment_re = regex::Regex::new(r"(?s)<!--.*?-->").unwrap();
    // Non-greedy, so two footnotes in one cell (a location with an "Earlier
    // code"/"Later code" pair, e.g. Worcestershire Parkway High Level) are
    // stripped as two separate matches rather than one run swallowing the
    // real code between them. The `\s*` tolerates whitespace between the
    // two closing `</span>` tags -- see `strip_popups`'s doc.
    let popup_re = regex::Regex::new(r#"(?s)<span class="popup".*?</span>\s*</span>"#).unwrap();
    let crs_token_re = regex::Regex::new(r"^[A-Z]{3}$").unwrap();
    let tiploc_token_re = regex::Regex::new(r"^[A-Z0-9]{2,7}$").unwrap();

    let mut matched_rows = 0usize;
    for row_caps in row_re.captures_iter(html) {
        matched_rows += 1;
        let cells: Vec<&str> = cell_re
            .captures_iter(&row_caps[1])
            .map(|c| c.get(1).unwrap().as_str())
            .collect();
        if cells.len() != 6 {
            continue;
        }
        let name = clean_html_text(&tag_re, &strip_popups(&popup_re, cells[0])?);
        let crs_list =
            extract_shape_valid_tokens(&popup_re, &comment_re, &tag_re, &crs_token_re, cells[1])?;
        let tiploc_list = extract_shape_valid_tokens(
            &popup_re,
            &comment_re,
            &tag_re,
            &tiploc_token_re,
            cells[3],
        )?;
        if crs_list.is_empty() {
            continue;
        }
        for crs in crs_list {
            data.crs_to_name
                .entry(crs.clone())
                .or_insert_with(|| name.clone());
            let entry = data.crs_to_tiploc.entry(crs).or_default();
            for tiploc in &tiploc_list {
                entry.insert(tiploc.clone());
            }
        }
    }
    if let Some(diagnostic) = suspicious_zero_row_match(html, matched_rows) {
        bail!(
            "{diagnostic} -- every CRS/TIPLOC on this page would silently read as unknown rather \
             than genuinely absent, so this refuses to proceed rather than risk that"
        );
    }
    Ok(())
}

fn clean_html_text(tag_re: &regex::Regex, s: &str) -> String {
    let stripped = tag_re.replace_all(s, "");
    let decoded = stripped
        .replace("&amp;", "&")
        .replace("&#x2716;", "")
        .replace("&nbsp;", " ");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/attribution` credits railwaycodes.org.uk only because the live
    /// tier scrapes its CRS pages (no committed file comes from it any
    /// more), so the credit and the scrape must come and go together. This
    /// crate states which in `site-credits.json` (`"railwaycodes": true`
    /// while it scrapes), checked here against this module's non-test code
    /// for a string-literal railwaycodes.org.uk URL. The web app's tests
    /// (`frontend/components/OpenDataAttribution.test.tsx`) check its
    /// `DATA_SOURCES` against the file, so nothing here reads the frontend.
    #[test]
    fn site_credits_say_whether_the_live_tier_scrapes_railwaycodes() {
        // This file as compiled, not whatever is on disk (N6).
        let this_file = include_str!("reference.rs");
        let non_test_code = this_file.split("#[cfg(test)]").next().unwrap_or_default();
        let scrapes = non_test_code.contains("\"https://www.railwaycodes.org.uk/");
        let credits: std::collections::BTreeMap<String, bool> =
            serde_json::from_str(include_str!("../site-credits.json"))
                .expect("site-credits.json is a JSON object of booleans");
        assert_eq!(
            credits.get("railwaycodes").copied(),
            Some(scrapes),
            "the live tier {} railwaycodes.org.uk: set `railwaycodes` to {scrapes} in \
             crates/line-catalogue-validator/site-credits.json (the web app's tests then \
             ask for its /attribution credit to match)",
            if scrapes {
                "scrapes"
            } else {
                "no longer scrapes"
            },
        );
    }

    /// LEG-24: the live tier identifies itself honestly and never
    /// impersonates a browser.
    #[test]
    fn live_tier_user_agent_is_honest_and_identifying() {
        assert!(USER_AGENT.starts_with("distant-signal-line-catalogue-validator/"));
        assert!(USER_AGENT.contains(ds_runtime::user_agent::PROJECT_URL));
        assert!(!USER_AGENT.contains("Mozilla"));
    }

    #[test]
    fn parses_a_real_crs_tiploc_row_shape() {
        let html = r"<table><tr><td>Euston</td><td>EUS</td><td>512900</td>
            <td>EUSTON</td><td>EUSTON</td><td>72410</td></tr></table>";
        let mut data = ReferenceData::default();
        parse_crs_tiploc_page(html, &mut data).unwrap();
        assert!(data.known_crs("EUS"));
        assert_eq!(data.tiploc_matches("EUS", "EUSTON"), Some(true));
        assert_eq!(data.tiploc_matches("EUS", "BOGUS"), Some(false));
        assert_eq!(data.crs_to_name.get("EUS"), Some(&"Euston".to_string()));
    }

    #[test]
    fn a_crs_with_no_tiploc_recorded_is_still_known_and_never_mismatches() {
        let html = r"<table><tr><td>Somewhere</td><td>SMW</td><td>1</td>
            <td></td><td></td><td></td></tr></table>";
        let mut data = ReferenceData::default();
        parse_crs_tiploc_page(html, &mut data).unwrap();
        assert!(data.known_crs("SMW"));
        assert_eq!(data.tiploc_matches("SMW", "ANYTHING"), Some(true));
    }

    /// Real markup, copied byte-for-byte from the live
    /// `https://www.railwaycodes.org.uk/crs/crs{a,g,m}.shtm` pages
    /// (2026-09-24), for the three footnote shapes that actually corrupted
    /// `reference-data/crs-tiploc.csv`: a footnote on the TIPLOC cell
    /// ("Original code" -> junk TIPLOC `CODE`, 242 rows), a footnote on the
    /// CRS cell ("See CRS explanation" -> junk CRS `SEE` and `CRS`, 54
    /// rows), and a footnote carrying a word that is itself a valid-looking
    /// CRS token ("conflicting raw data" -> the entirely fabricated CRS
    /// `RAW`). See [`strip_popups`].
    #[test]
    fn popup_footnotes_are_never_scraped_as_codes() {
        let html = r#"<table>
  <tr>
   <td>Abbey Wood</td>
   <td>ABW</td>
   <td>513100</td>
   <td>ABWD
ABBEYWD<span class="popup" onclick="popup26()"><span class="popuptext" id="myPopup26"><span class="close">&#x2716;</span>Original code</span></span>
</td>
   <td>ABBEYWOOD</td>
   <td>88601</td>
  </tr>
  <tr>
   <td>Glasgow Central High Level</td>
   <td>GLC<span class="popup" onclick="popup8()"><span class="popuptext" id="myPopup8"><span class="close">&#x2716;</span>See <a href="crs2.shtm">CRS explanation</a></span></span></td>
   <td>981300</td>
   <td>GLGC</td>
   <td>GLASGOW C</td>
   <td>07257</td>
  </tr>
  <tr>
   <td>Muck</td>
   <td>MUK MUC<span class="popup" onclick="popup2()"><span class="popuptext" id="myPopup2"><span class="close">&#x2716;</span>Code not certain; conflicting raw data</span></span></td>
   <td>906100</td>
   <td>MUCK</td>
   <td class="noshow"></td>
   <td>-</td>
  </tr>
</table>"#;
        let mut data = ReferenceData::default();
        parse_crs_tiploc_page(html, &mut data).unwrap();

        // The real codes on each row still parse, unchanged.
        assert_eq!(data.tiploc_matches("ABW", "ABWD"), Some(true));
        assert_eq!(data.tiploc_matches("ABW", "ABBEYWD"), Some(true));
        assert_eq!(data.tiploc_matches("GLC", "GLGC"), Some(true));
        assert_eq!(data.tiploc_matches("MUC", "MUCK"), Some(true));
        assert_eq!(data.tiploc_matches("MUK", "MUCK"), Some(true));

        // None of the footnote prose survives as a code.
        assert_eq!(data.tiploc_matches("ABW", "CODE"), Some(false));
        for fabricated in ["SEE", "CRS", "RAW", "NOT"] {
            assert!(
                !data.known_crs(fabricated),
                "{fabricated} is footnote prose, not a CRS code on any of these rows"
            );
        }

        // ...and the location name is the location, not the location plus
        // whatever its footnote says.
        assert_eq!(
            data.crs_to_name.get("GLC"),
            Some(&"Glasgow Central High Level".to_string())
        );
    }

    /// Regression guard on the committed snapshot itself, not just on the
    /// parser: the vendored CSV must not carry the footnote artifacts
    /// described in [`strip_popups`]. Reads the real
    /// `reference-data/crs-tiploc.csv` so a future hand-regeneration that
    /// forgets to strip footnotes fails here instead of silently shipping.
    #[test]
    fn vendored_crs_tiploc_snapshot_carries_no_footnote_artifacts() {
        let manifest_dir = common::manifest_dir!();
        let repo_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("crate lives at <repo>/crates/line-catalogue-validator");
        let data = ReferenceData::from_vendored_csvs(
            &repo_root.join("reference-data/crs-tiploc.csv"),
            &repo_root.join("reference-data/toc-codes.csv"),
        )
        .expect("the vendored reference CSVs must load");

        // `RAW` only ever existed as the word "raw" inside the note "Code
        // not certain; conflicting raw data" on railwaycodes.org.uk's Muck
        // row -- it is not a CRS code that has ever been issued.
        assert!(
            !data.known_crs("RAW"),
            "RAW is footnote prose, never an issued CRS code"
        );

        // No real TIPLOC is shared by a large number of unrelated CRS
        // codes; a token that is, is footnote prose (`CODE` reached 242).
        // Genuine multi-CRS TIPLOCs topped out at 4 in the railwaycodes
        // snapshot (e.g. CANWHRF: CWF/CWX/ZCW/ZQC) and at fewer in the
        // CORPUS one, so 6 is a comfortable ceiling that still catches the
        // artifact class by two orders of magnitude.
        let mut tiploc_to_crs: HashMap<&str, Vec<&str>> = HashMap::new();
        for (crs, tiplocs) in &data.crs_to_tiploc {
            for tiploc in tiplocs {
                tiploc_to_crs.entry(tiploc).or_default().push(crs);
            }
        }
        for (tiploc, crs_codes) in &tiploc_to_crs {
            assert!(
                crs_codes.len() <= 6,
                "TIPLOC {tiploc} is claimed by {} CRS codes ({crs_codes:?}) -- almost \
                 certainly a railwaycodes.org.uk footnote scraped as a code; see \
                 reference-data/line-catalogue-validation.md",
                crs_codes.len()
            );
        }

        // The `name` column must not carry a footnote's close-button glyph
        // or the note text that follows it.
        for (crs, name) in &data.crs_to_name {
            assert!(
                !name.contains('\u{2716}'),
                "name for {crs} carries a footnote close-button glyph: {name:?}"
            );
        }
    }

    /// Finding #2's repro: an HTML comment sitting in a code cell is a
    /// different markup shape from the popup spans
    /// `popup_footnotes_are_never_scraped_as_codes` covers, but the same
    /// bug class -- prose surviving into a code token.
    ///
    /// Two rows, because they exercise the fix's two separate halves:
    ///
    /// - Row 1 is finding #2's literal `<!-- see note -->` example. It
    ///   happens to *not* trip the pre-fix code, purely by accident of how
    ///   `tag_re`'s `<[^>]+>` is written: with no `>` anywhere inside the
    ///   comment, `<[^>]+>` greedily matches the *entire* `<!-- see note
    ///   -->` span (delimiters and text both) as a single "tag" and erases
    ///   it whole, incidentally masking the missing-comment-handling bug
    ///   for this one shape. It's kept here verbatim (per the review
    ///   finding) as a floor -- this exact string must keep working -- but
    ///   it does not by itself prove the fix does anything.
    /// - Row 2 is what actually reproduces the bug pre-fix, confirmed
    ///   empirically against the unpatched code before this fix landed: a
    ///   footnote comment containing so much as one inline `<a>` (the same
    ///   "See <a href=...>CRS explanation</a>" wording the real popup
    ///   fixtures above use, just inside a `<!--...-->` instead of a
    ///   `<span class="popup">`). The embedded tag's own `>` makes
    ///   `tag_re` stop matching partway through the comment, so
    ///   "CRS"/"explanation" survive as literal leftover text -- which the
    ///   pre-fix uppercase-then-filter order turns into a fabricated CRS
    ///   `CRS`, indistinguishable from the real Ely branch's genuine `CRS`
    ///   TIPLOC-turned-CRS-lookalike. `comment_re` stripping the whole
    ///   comment as one opaque unit (rather than relying on `tag_re`'s
    ///   incidental, shape-dependent behaviour) is what actually closes
    ///   this.
    #[test]
    fn html_comments_in_a_code_cell_are_never_scraped_as_codes() {
        let html = r#"<table>
  <tr>
   <td>Glasgow Central High Level</td>
   <td>GLC <!-- see note --></td>
   <td>981300</td>
   <td>GLGC</td>
   <td>GLASGOW C</td>
   <td>07257</td>
  </tr>
  <tr>
   <td>Muck</td>
   <td>MUC <!-- see <a href="crs2.shtm">CRS explanation</a> --></td>
   <td>906100</td>
   <td>MUCK</td>
   <td class="noshow"></td>
   <td>-</td>
  </tr>
</table>"#;
        let mut data = ReferenceData::default();
        parse_crs_tiploc_page(html, &mut data).unwrap();

        assert!(
            data.known_crs("GLC"),
            "the real code must still parse despite the trailing comment"
        );
        assert!(
            data.known_crs("MUC"),
            "the real code must still parse despite the trailing comment"
        );
        for fabricated in ["SEE", "NOTE", "CRS"] {
            assert!(
                !data.known_crs(fabricated),
                "{fabricated} is comment prose, not a CRS code on either of these rows -- it \
                 must be rejected by the shape check while still lowercase (or, for \"CRS\", \
                 stripped as part of the opaque comment span), not uppercased into a false \
                 match first"
            );
        }
    }

    /// Finding #4(a): the two closing `</span>` tags this site's popup
    /// markup nests don't have to be perfectly adjacent -- whitespace (a
    /// newline, in this fixture, as real HTML is often pretty-printed)
    /// between them must still strip cleanly rather than leaving the whole
    /// popup, unstripped, sitting in the cell.
    #[test]
    fn strip_popups_tolerates_whitespace_between_the_two_closing_spans() {
        let popup_re = regex::Regex::new(r#"(?s)<span class="popup".*?</span>\s*</span>"#).unwrap();
        let cell = "ABW<span class=\"popup\" onclick=\"popup1()\"><span class=\"popuptext\" id=\"myPopup1\"><span class=\"close\">x</span>Original code</span>\n  </span>";
        let stripped = strip_popups(&popup_re, cell)
            .expect("whitespace between the two closing spans must still strip cleanly");
        assert!(!stripped.contains("Original code"));
        assert!(!stripped.contains("class=\"popup\""));
    }

    /// Finding #4(b): the self-check. A popup shape this regex genuinely
    /// cannot match at all (here: the site wraps a footnote in a single
    /// `<span class="popup">...</span>` instead of the expected two-deep
    /// nesting) must fail loudly, not silently leave the prose in place --
    /// which is exactly what would have kept shipping fabricated codes
    /// like `RAW` with nothing in the logs to say why.
    #[test]
    fn strip_popups_errors_loudly_instead_of_silently_leaving_unstripped_prose() {
        let popup_re = regex::Regex::new(r#"(?s)<span class="popup".*?</span>\s*</span>"#).unwrap();
        let cell = r#"MUC<span class="popup" onclick="popup1()">Code not certain</span>"#;
        let err = strip_popups(&popup_re, cell).expect_err(
            "a single-span popup shape can never match the two-close pattern, so this must \
             surface as a loud error rather than silently returning the cell unstripped",
        );
        assert!(err.to_string().contains("popup"));
    }

    // -- Finding #3: a restyled `<tr>` must fail loudly, not silently empty
    // the reference set.

    #[test]
    fn suspicious_zero_row_match_is_none_when_rows_matched() {
        assert_eq!(
            suspicious_zero_row_match("<table><tr>...</tr></table>", 1),
            None
        );
    }

    #[test]
    fn suspicious_zero_row_match_is_none_for_a_genuinely_row_less_page() {
        // No `<tr` tag anywhere -- deliberately not this check's concern
        // (see its own doc comment for why).
        assert_eq!(
            suspicious_zero_row_match("<html><body>no table here</body></html>", 0),
            None
        );
    }

    #[test]
    fn suspicious_zero_row_match_flags_a_restyled_row_with_zero_matches() {
        // A `<tr class="odd">` row is real markup -- `html.contains("<tr")`
        // -- that this parser's literal `<tr>` pattern (by design, matching
        // `matched_rows: 0` here) no longer matches.
        let diagnostic =
            suspicious_zero_row_match(r#"<table><tr class="odd"><td>EUS</td></tr></table>"#, 0);
        assert!(
            diagnostic.is_some(),
            "a page with real <tr tags but zero regex matches must be flagged"
        );
    }

    #[test]
    fn parse_crs_tiploc_page_fails_loudly_on_a_restyled_row_attribute() {
        // Same real row shape as `parses_a_real_crs_tiploc_row_shape` above,
        // except the site now emits `<tr class="odd">` instead of a bare
        // `<tr>` -- the exact restyle this finding describes. Before this
        // fix this returned `Ok(())` with `data` silently left empty (every
        // CRS on the page "not found"); it must now fail loudly instead.
        let html = r#"<table><tr class="odd"><td>Euston</td><td>EUS</td><td>512900</td>
            <td>EUSTON</td><td>EUSTON</td><td>72410</td></tr></table>"#;
        let mut data = ReferenceData::default();
        let err = parse_crs_tiploc_page(html, &mut data)
            .expect_err("a restyled row that matches zero <tr>...</tr> patterns must be loud");
        assert!(err.to_string().contains("row"));
        assert!(data.crs_to_tiploc.is_empty());
    }

    // -- Finding #4: HTML entities in a code cell must be decoded before
    // the shape-check/tokenizing step.

    #[test]
    fn extract_shape_valid_tokens_decodes_nbsp_between_two_codes() {
        // `&nbsp;` (not a real space character) sitting between two codes
        // in the raw markup used to merge them into one oversized token
        // that fails the shape check -- both real codes silently vanish.
        let popup_re = regex::Regex::new(r#"(?s)<span class="popup".*?</span>\s*</span>"#).unwrap();
        let comment_re = regex::Regex::new(r"(?s)<!--.*?-->").unwrap();
        let tag_re = regex::Regex::new(r"<[^>]+>").unwrap();
        let crs_token_re = regex::Regex::new(r"^[A-Z]{3}$").unwrap();

        let tokens = extract_shape_valid_tokens(
            &popup_re,
            &comment_re,
            &tag_re,
            &crs_token_re,
            "ABW&nbsp;ABC",
        )
        .unwrap();
        assert_eq!(
            tokens,
            vec!["ABW".to_string(), "ABC".to_string()],
            "an undecoded &nbsp; must not merge two real codes into one unmatched token"
        );
    }

    #[test]
    fn extract_shape_valid_tokens_decodes_amp_without_fabricating_a_code() {
        let popup_re = regex::Regex::new(r#"(?s)<span class="popup".*?</span>\s*</span>"#).unwrap();
        let comment_re = regex::Regex::new(r"(?s)<!--.*?-->").unwrap();
        let tag_re = regex::Regex::new(r"<[^>]+>").unwrap();
        let crs_token_re = regex::Regex::new(r"^[A-Z]{3}$").unwrap();

        // A decoded `&amp;` becomes a literal `&`, which still fails the
        // CRS shape check on its own -- this just confirms decoding runs
        // without panicking or fabricating anything from it, alongside the
        // real code in the same cell.
        let tokens = extract_shape_valid_tokens(
            &popup_re,
            &comment_re,
            &tag_re,
            &crs_token_re,
            "EUS &amp; MORE",
        )
        .unwrap();
        assert_eq!(tokens, vec!["EUS".to_string()]);
    }

    #[test]
    fn extract_shape_valid_tokens_falls_back_gracefully_on_a_bare_ampersand() {
        // A bare `&` with no entity syntax after it is invalid per strict
        // HTML-entity decoding, but is common enough in scraped real-world
        // HTML that this must degrade to the undecoded text, not fail the
        // whole cell.
        let popup_re = regex::Regex::new(r#"(?s)<span class="popup".*?</span>\s*</span>"#).unwrap();
        let comment_re = regex::Regex::new(r"(?s)<!--.*?-->").unwrap();
        let tag_re = regex::Regex::new(r"<[^>]+>").unwrap();
        let crs_token_re = regex::Regex::new(r"^[A-Z]{3}$").unwrap();

        let tokens = extract_shape_valid_tokens(
            &popup_re,
            &comment_re,
            &tag_re,
            &crs_token_re,
            "EUS & MORE",
        )
        .unwrap();
        assert_eq!(
            tokens,
            vec!["EUS".to_string()],
            "the real code in the same cell must still parse despite the bare ampersand"
        );
    }

    #[test]
    fn extra_toc_codes_are_added_to_the_list() {
        let mut list = HashMap::from([("LD".to_string(), "Lumo".to_string())]);
        let extra = HashMap::from([("LF".to_string(), "First Rail Stirling Lumo".to_string())]);
        merge_extra_toc_codes(&mut list, extra).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list["LF"], "First Rail Stirling Lumo");
    }

    #[test]
    fn an_extra_toc_code_the_list_now_carries_is_an_error() {
        let mut list = HashMap::from([("LF".to_string(), "Lumo West".to_string())]);
        let extra = HashMap::from([("LF".to_string(), "First Rail Stirling Lumo".to_string())]);
        let err = merge_extra_toc_codes(&mut list, extra).unwrap_err();
        assert!(format!("{err:#}").contains("delete"), "{err:#}");
        assert_eq!(list["LF"], "Lumo West", "the feed's name is untouched");
    }

    /// The committed extras file loads, adds `LF`, and overlaps nothing in
    /// the committed Knowledgebase snapshot.
    #[test]
    fn committed_extra_toc_codes_fill_gaps_in_the_committed_snapshot() {
        let manifest_dir = common::manifest_dir!();
        let root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("crate lives at <repo>/crates/line-catalogue-validator");
        let mut data = ReferenceData::from_vendored_csvs(
            &root.join("reference-data/crs-tiploc.csv"),
            &root.join("reference-data/toc-codes.csv"),
        )
        .unwrap();
        assert!(!data.known_operator("LF"));
        data.add_extra_toc_codes(&root.join("reference-data/extra-toc-codes.csv"))
            .unwrap();
        assert!(data.known_operator("LF"));
        assert!(data.known_operator("LD"));
    }

    fn vendored_toc_codes_csv() -> std::path::PathBuf {
        common::manifest_dir!()
            .parent()
            .and_then(Path::parent)
            .expect("crate lives at <repo>/crates/line-catalogue-validator")
            .join("reference-data/toc-codes.csv")
    }

    /// Without RDM credentials the live tier's operator codes are exactly
    /// the vendored Knowledgebase snapshot -- no network, and in particular
    /// no railwaycodes.org.uk operator-codes scrape.
    #[tokio::test]
    async fn live_operator_codes_without_rdm_credentials_are_the_vendored_snapshot() {
        let csv = vendored_toc_codes_csv();
        let client = reqwest::Client::new();
        let live = live_toc_codes(&client, &csv, None, None).await.unwrap();
        assert_eq!(live, load_toc_codes_csv(&csv).unwrap());
        assert!(live.contains_key("GW"));

        // Only one of the two set is the same as neither.
        let live = live_toc_codes(&client, &csv, Some("key"), None)
            .await
            .unwrap();
        assert_eq!(live, load_toc_codes_csv(&csv).unwrap());
    }

    /// A configured-but-failing RDM feed falls back to the vendored
    /// snapshot rather than failing the run or returning nothing.
    #[tokio::test]
    async fn live_operator_codes_fall_back_to_the_vendored_snapshot_when_rdm_fails() {
        let csv = vendored_toc_codes_csv();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        // Port 9 on loopback: nothing listens, so the connection is refused.
        let live = live_toc_codes(&client, &csv, Some("key"), Some("http://127.0.0.1:9/tocs"))
            .await
            .unwrap();
        assert_eq!(live, load_toc_codes_csv(&csv).unwrap());
    }
}

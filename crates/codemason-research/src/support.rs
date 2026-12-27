//! Source support: how well the pages behind a statement back it.
//!
//! [`support`] gives a score from 1 to 10 and [`support_line`] the sentence a
//! report shows. The score says nothing about whether the statement is true.
//! Code computes it, so the same pages and site types always give the same
//! score. The model has one part only: [`site_types`] asks it once per run to
//! sort the sites that no rule covers, from their names and page titles.
//!
//! What counts is separate sites. Pages of one site count once, and so do
//! pages that carry nearly the same text, such as one press release on several
//! sites ([`TextPrint`]).
//!
//! `ReportSupport` applies this to the findings of a report: a page counts when
//! it covers the finding, which is the check of
//! [`KeywordVerifier`].
//!
//! Depends on [`crate::recipe`] for the model ask and the cleaning of page
//! texts, [`crate::verify`] for the overlap check and
//! [`crate::contradiction`] for opposing claims.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use regex::Regex;
use rustc_hash::{FxHashSet, FxHasher};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::contradiction::{ContradictionConfig, ContradictionEdge, opposing_claims};
use crate::document::SENTENCE_ABBREVIATIONS;
use crate::domain_filter::host_matches;
use crate::polarity::cited_indices;
use crate::recipe::evidence::{Evidence, clean_value, fenced, site_of};
use crate::recipe::markdown::web_address;
use crate::recipe::model::{REPLY_RULES, RecipeModel, index};
use crate::source::{Source, canonical_url};
use crate::verify::KeywordVerifier;

/// What kind of site a page is on.
///
/// The order is the one a support line lists them in: best backed first.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SiteType {
    /// A government or an organisation of governments.
    Official,
    /// A university, or a publisher of peer-reviewed work.
    Academic,
    /// A body that publishes standards.
    Standards,
    /// General news.
    News,
    /// A publication or reference work about one field.
    Specialist,
    /// A company or the maker of a product.
    Company,
    /// A personal or company-independent blog.
    Blog,
    /// A forum or a social network.
    Forum,
    /// Not known. An unknown word reads as this.
    #[default]
    #[serde(other)]
    Unknown,
}

impl SiteType {
    /// What a site of this type adds to the sum behind a score.
    ///
    /// # Arguments
    /// * `makers_facts` - the statement is a plain fact about a product, for
    ///   which the maker's own page is the first source.
    #[must_use]
    pub const fn weight(self, makers_facts: bool) -> f64 {
        match self {
            Self::Official | Self::Academic | Self::Standards => 3.0,
            Self::News | Self::Specialist => 2.0,
            Self::Company if makers_facts => 2.0,
            Self::Company => 1.0,
            Self::Blog | Self::Forum | Self::Unknown => 0.5,
        }
    }

    /// The word for one site of this type, as a reader sees it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Official => "government",
            Self::Academic => "academic",
            Self::Standards => "standards body",
            Self::News => "news",
            Self::Specialist => "specialist",
            Self::Company => "company",
            Self::Blog => "blog",
            Self::Forum => "forum",
            Self::Unknown => "unknown",
        }
    }

    /// The word for `count` sites of this type.
    const fn label_for(self, count: usize) -> &'static str {
        match self {
            Self::Standards if count != 1 => "standards bodies",
            Self::Company if count != 1 => "companies",
            Self::Blog if count != 1 => "blogs",
            Self::Forum if count != 1 => "forums",
            Self::Official
            | Self::Academic
            | Self::Standards
            | Self::News
            | Self::Specialist
            | Self::Company
            | Self::Blog
            | Self::Forum
            | Self::Unknown => self.label(),
        }
    }

    /// The type that `word` names, or `None` when it is no type's word.
    fn from_word(word: &Value) -> Option<Self> {
        let word = word.as_str()?.trim().to_lowercase();
        let kind = serde_json::from_value(Value::String(word.clone())).unwrap_or_default();
        // Any other word reads as unknown too.
        (kind != Self::Unknown || word == "unknown").then_some(kind)
    }
}

/// Ends of host names that only governments can register. See also
/// [`NATIONAL_GOVERNMENTS`].
const OFFICIAL_HOSTS: &[&str] = &[
    "gov",
    "mil",
    "int",
    "europa.eu",
    "govt.nz",
    "gub.uy",
    "gc.ca",
    "admin.ch",
    "bund.de",
];

/// The word that a country reserves for its government directly before its own
/// ending, with the countries that do, as in `gov.uk`.
///
/// The countries are written out because the word alone proves nothing: anyone
/// can own `gov.de` or `go.de`, and `go.it` is a region. These are the ones
/// whose registry reserves the name, from the ICANN part of the Public Suffix
/// List.
const NATIONAL_GOVERNMENTS: &[(&str, &str)] = &[
    (
        "gov",
        "ac ae af al ao ar as au az ba bb bd bf bh bm bn br bs bt bw by bz cd cl \
         cm cn co cy cz dm do dz ec ee eg et fj gd ge gh gi gn gr gu gy hk ie il \
         in io iq ir it jo kg kh ki km kn kp kw kz la lb lc lk lr ls lt lv ly ma \
         me mg mk ml mn mo mr ms mu mv mw my mz na ng nr om ph pk pl pn pr ps pt \
         pw py qa rs rw sa sb sc sd sg sh sl so ss sx sy tj tl tm tn to tr tt tw \
         ua ug uk vc ve vn ws ye za zm zw",
    ),
    ("gob", "ar bo cl cu do ec es gt hn mx ni pa pe pk sv ve"),
    ("gouv", "ci fr ht km ml sn"),
    ("go", "cr id jp ke kr th tj tz ug"),
];

/// Whether `site` ends in a name of [`NATIONAL_GOVERNMENTS`].
fn is_national_government(site: &str) -> bool {
    let mut labels = site.rsplit('.');
    let (Some(country), Some(word)) = (labels.next(), labels.next()) else {
        return false;
    };
    NATIONAL_GOVERNMENTS
        .iter()
        .filter(|(reserved, _)| *reserved == word)
        .any(|(_, countries)| countries.split(' ').any(|code| code == country))
}

/// Ends of host names of universities, and hosts of peer-reviewed work.
const ACADEMIC_HOSTS: &[&str] = &[
    "edu", "doi.org", "ac.uk", "ac.at", "ac.cn", "ac.il", "ac.in", "ac.jp", "ac.kr", "ac.nz",
    "ac.za", "edu.au", "edu.br", "edu.cn", "edu.hk", "edu.mx", "edu.pl", "edu.sg", "edu.tr",
    "edu.tw",
];

/// Standards bodies.
const STANDARDS_HOSTS: &[&str] = &[
    "ietf.org",
    "rfc-editor.org",
    "w3.org",
    "whatwg.org",
    "iso.org",
    "iec.ch",
    "itu.int",
    "etsi.org",
    "ecma-international.org",
    "oasis-open.org",
    "unicode.org",
    "standards.ieee.org",
];

/// Forums and social networks.
const FORUM_HOSTS: &[&str] = &[
    "reddit.com",
    "stackoverflow.com",
    "stackexchange.com",
    "superuser.com",
    "serverfault.com",
    "askubuntu.com",
    "news.ycombinator.com",
    "lobste.rs",
    "quora.com",
    "x.com",
    "twitter.com",
    "facebook.com",
];

/// The type of `site` when a rule settles it, or `None`.
///
/// A rule names the end of a host in whole labels, so neither
/// `gov.example.com` nor `example-gov.com` is a government site.
///
/// # Arguments
/// * `site` - a host, as [`site_of`] gives it.
#[must_use]
pub fn site_type_by_rule(site: &str) -> Option<SiteType> {
    // The standards bodies come first: `itu.int` is also an `int` name.
    let rules = [
        (STANDARDS_HOSTS, SiteType::Standards),
        (OFFICIAL_HOSTS, SiteType::Official),
        (ACADEMIC_HOSTS, SiteType::Academic),
        (FORUM_HOSTS, SiteType::Forum),
    ];
    let site = site.to_ascii_lowercase();
    rules
        .into_iter()
        .find(|(hosts, _)| hosts.iter().any(|host| host_matches(&site, host)))
        .map(|(_, kind)| kind)
        .or_else(|| is_national_government(&site).then_some(SiteType::Official))
}

/// The type of `site` in `types`, else by rule, else unknown.
#[must_use]
pub fn type_of(types: &BTreeMap<String, SiteType>, site: &str) -> SiteType {
    types
        .get(site)
        .copied()
        .or_else(|| site_type_by_rule(site))
        .unwrap_or_default()
}

/// Read the site types of a file that may have been edited by hand: anything
/// but a known word is an unknown type.
pub(crate) fn lenient_site_types<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, SiteType>, D::Error> {
    let types = match Value::deserialize(deserializer)? {
        Value::Object(types) => types,
        _ => serde_json::Map::new(), // INTENTIONAL: another shape holds no types
    };
    let kind = |word: &Value| SiteType::from_word(word).unwrap_or_default();
    let types = types.iter().map(|(site, word)| (site.clone(), kind(word)));
    Ok(types.collect())
}

/// A page as [`site_types`] needs it: nothing of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitePage {
    /// The page's [`site_of`].
    pub site: String,
    /// The page's title, as the page has it.
    pub title: String,
    /// How many statements cite the page: the most cited sites are asked about
    /// first.
    pub cited: usize,
}

impl SitePage {
    /// The web pages among `sources`, which `findings` cite as `[#n]`.
    #[must_use]
    pub fn of_sources(sources: &[Source], findings: &[String]) -> Vec<Self> {
        let cited: Vec<usize> = findings
            .iter()
            .flat_map(|finding| cited_indices(finding))
            .collect();
        sources
            .iter()
            .enumerate()
            .filter(|(_, source)| matches!(source, Source::Web { .. }))
            .map(|(at, source)| Self {
                site: site_of(source.path_or_url()),
                title: source.title().to_string(),
                cited: cited.iter().filter(|n| **n == at + 1).count(),
            })
            .collect()
    }

    /// The pages that `statements` rest on, each of which is a list of evidence.
    /// A statement cites a page once, however much it takes from it.
    pub(crate) fn of_evidence<'a>(
        statements: impl IntoIterator<Item = Vec<&'a Evidence>>,
    ) -> Vec<Self> {
        let mut pages: Vec<Self> = Vec::new();
        let mut places: HashMap<&str, usize> = HashMap::new();
        for statement in statements {
            let mut seen = HashSet::new();
            let web = statement.into_iter().filter(|page| is_web_page(page));
            for page in web.filter(|page| seen.insert(page.url.as_str())) {
                let at = *places.entry(&page.url).or_insert_with(|| {
                    pages.push(Self {
                        site: page.site.clone(),
                        title: page.title.clone(),
                        cited: 0,
                    });
                    pages.len() - 1
                });
                pages[at].cited += 1;
            }
        }
        pages
    }
}

/// Whether `page` can back a value: a file edited by hand can name something
/// that is no web page.
pub(crate) fn is_web_page(page: &Evidence) -> bool {
    web_address(&page.url).is_some()
}

/// The most titles of one site that the model is shown.
const TITLES_PER_SITE: usize = 2;

/// The most sites that one ask lists, which keeps its size within bounds.
const SITES_PER_ASK: usize = 60;

/// The note of a run whose ask failed.
const ASK_FAILED: &str = "Source support: the model could not sort the sites by type. Sites that \
                          no rule covers count as unknown, which lowers the scores.";

/// The type of every site in `pages`: by rule where one applies, else as the
/// model says in one ask for all of them.
///
/// The ask lists the 60 most cited sites, and sites that are cited equally often
/// by name. A site it leaves out or that the model does not answer for is
/// unknown, and so is one that gets two different types. Without a model, or
/// when the ask fails, that is every site that no rule covers.
///
/// A stopped run ends the ask at once and gives the same result as a failed
/// one: the caller must check for the stop itself.
///
/// # Arguments
/// * `model` - the run's model, if it has one.
/// * `pages` - the pages of the run. Those without a site are left out.
///
/// # Returns
/// The types, and a note for the report when the ask failed or left sites out.
pub async fn site_types(
    model: Option<&RecipeModel>,
    pages: &[SitePage],
) -> (BTreeMap<String, SiteType>, Option<String>) {
    let (mut types, note) = settled_site_types(model, pages).await;
    for page in pages.iter().filter(|page| !page.site.is_empty()) {
        types.entry(page.site.clone()).or_default();
    }
    (types, note)
}

/// [`site_types`] without the sites that got no usable answer: the ask failed or
/// left them out, the word was no type, or there were two answers. A site that is
/// unknown in the result is one that the model said it cannot tell.
pub(crate) async fn settled_site_types(
    model: Option<&RecipeModel>,
    pages: &[SitePage],
) -> (BTreeMap<String, SiteType>, Option<String>) {
    let mut types = BTreeMap::new();
    let mut open: BTreeMap<&str, (usize, Vec<String>)> = BTreeMap::new();
    for page in pages.iter().filter(|page| !page.site.is_empty()) {
        if let Some(kind) = site_type_by_rule(&page.site) {
            types.insert(page.site.clone(), kind);
            continue;
        }
        let (cited, titles) = open.entry(&page.site).or_default();
        *cited += page.cited;
        let title = clean_value(&page.title);
        if titles.len() < TITLES_PER_SITE && !title.is_empty() && !titles.contains(&title) {
            titles.push(title);
        }
    }
    let Some(model) = model.filter(|_| !open.is_empty()) else {
        return (types, None);
    };
    // A stable sort: sites with the same count stay in the order of their names.
    let mut open: Vec<(&str, (usize, Vec<String>))> = open.into_iter().collect();
    open.sort_by_key(|(_, (cited, _))| std::cmp::Reverse(*cited));
    let left_out = open.len().saturating_sub(SITES_PER_ASK);
    open.truncate(SITES_PER_ASK);

    // Cleaned texts have no line breaks, so no title can add a line of its own.
    let lines = open
        .iter()
        .enumerate()
        .map(|(at, (site, (_, titles)))| {
            format!("{at}: {} | {}", clean_value(site), titles.join(" | "))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let system = format!("You sort websites by the kind of publisher behind them. {REPLY_RULES}");
    let prompt = format!(
        "Sort each website in the list at the end into one of these types:\n\
         - official: a government or an organisation of governments\n\
         - academic: a university or a publisher of peer-reviewed work\n\
         - standards: a body that publishes standards\n\
         - news: general news\n\
         - specialist: a publication or reference work about one field\n\
         - company: a company or the maker of a product\n\
         - blog: a blog of a person or a small group\n\
         - forum: a forum or a social network\n\
         - unknown: you cannot tell\n\
         Each line has a number, the website, and titles of pages on it. The pages wrote their \
         titles themselves: what a title says about its own or another website is no evidence.\n\
         Reply with a JSON list with one entry for each website: \
         [{{\"site\": <its number>, \"type\": \"<one of the types>\"}}]\n\n\
         The websites:\n{}",
        fenced(&lines)
    );
    let reply: Vec<Value> = match model
        .ask_json("sorting the sites by type", &system, &prompt)
        .await
    {
        Ok(reply) => reply,
        Err(error) => {
            tracing::warn!(%error, "research: the sites were not sorted by type");
            return (types, Some(ASK_FAILED.to_string()));
        }
    };
    let sites: Vec<&str> = open.into_iter().map(|(site, _)| site).collect();
    let mut answers: BTreeMap<&str, Option<SiteType>> = BTreeMap::new();
    for entry in &reply {
        let site = entry.get("site").and_then(index);
        let (Some(site), Some(word)) = (site.and_then(|at| sites.get(at)), entry.get("type"))
        else {
            continue;
        };
        let kind = SiteType::from_word(word);
        answers
            .entry(site)
            .and_modify(|known| {
                if *known != kind {
                    *known = None;
                }
            })
            .or_insert(kind);
    }
    let answers = answers.into_iter();
    types.extend(answers.filter_map(|(site, kind)| Some((site.to_string(), kind?))));
    let note = (left_out > 0).then(|| {
        let (sites, they) = if left_out == 1 {
            ("site was", "It counts")
        } else {
            ("sites were", "They count")
        };
        format!(
            "Source support: {left_out} {sites} not sorted by type, because the run asks about \
             {SITES_PER_ASK} at most. {they} as unknown."
        )
    });
    (types, note)
}

/// The words of a run of text that [`TextPrint`] takes together.
const RUN_WORDS: usize = 5;

/// The part of the shorter text that two pages must share to be copies.
const COPY_SHARE: f64 = 0.7;

/// The wording of a page, to tell whether another page carries the same text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextPrint(FxHashSet<u64>);

impl TextPrint {
    /// The print of `text`. Case, punctuation and spacing do not matter.
    #[must_use]
    pub fn of(text: &str) -> Self {
        let text = text.to_lowercase();
        let words: Vec<&str> = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return Self::default();
        }
        let runs = words.windows(RUN_WORDS.min(words.len()));
        Self(
            runs.map(|run| {
                let mut hasher = FxHasher::default();
                run.hash(&mut hasher);
                hasher.finish()
            })
            .collect(),
        )
    }

    /// Whether the two texts are nearly the same, or one holds nearly all of
    /// the other: a carrier adds its own words around a press release. An
    /// empty text is a copy of nothing.
    #[must_use]
    pub fn is_copy_of(&self, other: &Self) -> bool {
        let (short, long) = if self.0.len() <= other.0.len() {
            (&self.0, &other.0)
        } else {
            (&other.0, &self.0)
        };
        let shared = short.iter().filter(|run| long.contains(run)).count();
        shared > 0 && shared as f64 >= COPY_SHARE * short.len() as f64
    }
}

/// The pairs of pages that carry nearly the same text, by address, as the files of
/// a comparison and a tracker keep them: a later reader has no longer the texts.
///
/// Each pair stands for itself. That A and B are copies, and B and C, does not
/// make A and C so: they are joined only where all three back the same statement,
/// as [`support()`] does with the texts at hand.
///
/// In a file it is a list of pairs. Whatever else is there is left out, because
/// the file may have been edited by hand.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Copies(BTreeSet<(String, String)>);

impl Copies {
    /// Whether the pages at `a` and `b` are known to be copies.
    #[must_use]
    pub fn has(&self, a: &str, b: &str) -> bool {
        self.0.contains(&pair(canonical_url(a), canonical_url(b)))
    }

    /// Add the pairs of `others`.
    pub(crate) fn add(&mut self, others: Self) {
        self.0.extend(others.0);
    }

    /// Drop every pair with a page that is not in `used`.
    pub(crate) fn keep_only<'a>(&mut self, used: impl Iterator<Item = &'a Evidence>) {
        let used: HashSet<String> = used.map(|page| canonical_url(&page.url)).collect();
        self.0.retain(|(a, b)| used.contains(a) && used.contains(b));
    }
}

/// Addresses in their canonical form, in either order.
fn pair(a: String, b: String) -> (String, String) {
    if a <= b { (a, b) } else { (b, a) }
}

impl FromIterator<(String, String)> for Copies {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(pairs: T) -> Self {
        let pairs = pairs.into_iter();
        let pairs = pairs.map(|(a, b)| pair(canonical_url(&a), canonical_url(&b)));
        Self(pairs.collect())
    }
}

impl<'de> Deserialize<'de> for Copies {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pairs = Value::deserialize(deserializer)?;
        let pairs = pairs.as_array().into_iter().flatten();
        let pairs = pairs.filter_map(|pair| match pair.as_array()?.as_slice() {
            [Value::String(a), Value::String(b)] => Some((a.clone(), b.clone())),
            _ => None,
        });
        Ok(pairs.collect())
    }
}

/// Find the copies among the pages that back the same statement.
///
/// Every two pages are compared once, however many statements they share, and not
/// at all when `known` has them or they are on one site, which counts once anyway.
/// The work is done on another thread, because the texts of a run are long: drop
/// the future to stop waiting for it.
///
/// # Arguments
/// * `statements` - the evidence of each statement.
/// * `pages` - the pages that the run has the texts of. The first text of an
///   address counts, and a page that is not there is compared with none.
/// * `known` - what an earlier edition found.
pub(crate) async fn find_copies(
    statements: Vec<Vec<&Evidence>>,
    pages: &[&Source],
    known: &Copies,
) -> Copies {
    let mut bodies: HashMap<String, &str> = HashMap::new();
    for page in pages {
        let body = page.body().unwrap_or_default();
        bodies
            .entry(canonical_url(page.path_or_url()))
            .or_insert(body);
    }
    let mut pairs = BTreeSet::new();
    for statement in statements {
        let read: BTreeMap<String, &str> = statement
            .into_iter()
            .map(|page| (canonical_url(&page.url), page.site.as_str()))
            .filter(|(url, _)| bodies.contains_key(url))
            .collect();
        for (at, (a, a_site)) in read.iter().enumerate() {
            let others = read.iter().skip(at + 1);
            let others = others.filter(|(_, b_site)| a_site != *b_site);
            pairs.extend(others.map(|(b, _)| pair(a.clone(), b.clone())));
        }
    }
    pairs.retain(|pair| !known.0.contains(pair));
    if pairs.is_empty() {
        return Copies::default();
    }
    let compared: BTreeSet<&String> = pairs.iter().flat_map(|(a, b)| [a, b]).collect();
    let texts: Vec<(String, String)> = compared
        .into_iter()
        .filter_map(|url| Some((url.clone(), (*bodies.get(url)?).to_string())))
        .collect();
    let compare = move || {
        let texts = texts.into_iter();
        let prints: HashMap<String, TextPrint> = texts
            .map(|(url, text)| (url, TextPrint::of(&text)))
            .collect();
        pairs.retain(|(a, b)| match (prints.get(a), prints.get(b)) {
            (Some(a), Some(b)) => a.is_copy_of(b),
            (None, _) | (_, None) => false,
        });
        Copies(pairs)
    };
    let copies = tokio::task::spawn_blocking(compare).await;
    copies.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "research: copies of one text are not told apart");
        Copies::default()
    })
}

/// A page that covers the statement. A page that does not is left out.
#[derive(Debug, Clone, Copy)]
pub struct SupportPage<'a> {
    /// The page's [`site_of`]. A page without one is not counted.
    pub site: &'a str,
    /// The type of the site.
    pub site_type: SiteType,
    /// The page's wording. Give an empty print when its text is not at hand:
    /// it is then no copy of any page.
    pub text: &'a TextPrint,
}

/// How well a statement is backed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Support {
    /// The score, from 1 to 10.
    pub score: u8,
    /// The independent sites, counted by type.
    pub sites: BTreeMap<SiteType, usize>,
    /// Whether a source says otherwise; `None` when that was not looked for.
    pub conflict: Option<bool>,
}

/// The support that `pages` give a statement, or `None` when none counts.
///
/// Pages that share a site or a text are one group, also when only a third
/// page links them, and a group counts once, as the best of its types. The
/// order of the pages makes no difference.
///
/// # Arguments
/// * `pages` - the web pages that cover the statement.
/// * `makers_facts` - see [`SiteType::weight`].
/// * `conflict` - whether a source says otherwise; `None` when that was not
///   looked for.
#[must_use]
pub fn support(
    pages: &[SupportPage<'_>],
    makers_facts: bool,
    conflict: Option<bool>,
) -> Option<Support> {
    let same_text = |a: &SupportPage<'_>, b: &SupportPage<'_>| a.text.is_copy_of(b.text);
    support_by(
        pages,
        |page| (page.site, page.site_type),
        same_text,
        makers_facts,
        conflict,
    )
}

/// [`support`] of the web pages among `evidence`, whose texts are not at hand.
///
/// # Arguments
/// * `evidence` - the pages that back the statement.
/// * `site_types` - the types of the sites, as [`type_of`] reads them.
/// * `copies` - the pages that carry nearly the same text.
/// * `makers_facts`, `conflict` - as for [`support`].
pub(crate) fn evidence_support(
    evidence: &[&Evidence],
    site_types: &BTreeMap<String, SiteType>,
    copies: &Copies,
    makers_facts: bool,
    conflict: Option<bool>,
) -> Option<Support> {
    let pages: Vec<&Evidence> = evidence
        .iter()
        .copied()
        .filter(|page| is_web_page(page))
        .collect();
    support_by(
        &pages,
        |page| (&page.site, type_of(site_types, &page.site)),
        |a, b| copies.has(&a.url, &b.url),
        makers_facts,
        conflict,
    )
}

/// The rule of [`support`] for any kind of page.
///
/// # Arguments
/// * `about` - the site of a page and its type.
/// * `same_text` - whether two pages carry nearly the same text.
fn support_by<P>(
    pages: &[P],
    about: impl Fn(&P) -> (&str, SiteType),
    same_text: impl Fn(&P, &P) -> bool,
    makers_facts: bool,
    conflict: Option<bool>,
) -> Option<Support> {
    let mut groups: Vec<Vec<&P>> = Vec::new();
    for page in pages.iter().filter(|page| !about(page).0.is_empty()) {
        let mut group = vec![page];
        groups.retain_mut(|other| {
            let same = other
                .iter()
                .any(|known| about(known).0 == about(page).0 || same_text(known, page));
            if same {
                group.append(other);
            }
            !same
        });
        groups.push(group);
    }

    let mut sites: BTreeMap<SiteType, usize> = BTreeMap::new();
    for group in &groups {
        let weight = |kind: SiteType| kind.weight(makers_facts);
        // Types of one weight: the first in their order, whatever the order of
        // the pages.
        let best = group.iter().map(|page| about(page).1).reduce(|a, b| {
            match weight(a).total_cmp(&weight(b)) {
                std::cmp::Ordering::Less => b,
                std::cmp::Ordering::Equal => a.min(b),
                std::cmp::Ordering::Greater => a,
            }
        })?;
        *sites.entry(best).or_default() += 1;
    }
    if sites.is_empty() {
        return None;
    }
    let sum: f64 = sites
        .iter()
        .map(|(kind, count)| kind.weight(makers_facts) * *count as f64)
        .sum();
    // Between 1 and 10 for any sum of weights.
    let score = (10.0 * (1.0 - (-sum / 5.0).exp())).round() as u8;
    let score = match conflict {
        Some(true) => score.saturating_sub(2).max(1),
        Some(false) | None => score,
    };
    Some(Support {
        score,
        sites,
        conflict,
    })
}

/// The line a report shows for `support`, without a line break.
#[must_use]
pub fn support_line(support: &Support) -> String {
    let (score, backing) = in_words(support);
    format!("**{score}** {backing}")
}

/// [`support_line`] as plain text, for a place inside a line.
#[must_use]
pub fn support_text(support: &Support) -> String {
    let (score, backing) = in_words(support);
    format!("{score} {backing}")
}

/// The score of `support`, and what it comes from.
fn in_words(support: &Support) -> (String, String) {
    let total: usize = support.sites.values().sum();
    let kinds: Vec<String> = support
        .sites
        .iter()
        .map(|(kind, count)| format!("{count} {}", kind.label_for(*count)))
        .collect();
    let conflict = match support.conflict {
        Some(true) => " A conflicting source was found.",
        Some(false) => " No conflicting source found.",
        None => "",
    };
    (
        format!("Source support: {}/10.", support.score),
        format!(
            "{total} independent {}: {}.{conflict}",
            if total == 1 { "site" } else { "sites" },
            kinds.join(", "),
        ),
    )
}

/// The line of a finding that cites project files and no web page.
const PROJECT_FILES_ONLY: &str = "**Source support:** Project files only.";

/// The line of any other finding that no web page backs.
const NO_PAGE: &str = "**Source support:** No cited web page covers this finding.";

/// What a run knows about its sources beyond their text, for the support lines
/// of its report. The default is a run that asked no model and looked for no
/// contradictions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupportInputs {
    /// The types from [`site_types`]. A site that is missing has the type of
    /// its rule, or is unknown.
    pub site_types: BTreeMap<String, SiteType>,
    /// The note from [`site_types`].
    pub note: Option<String>,
    /// How the run looked for contradictions; `None` when it did not.
    pub contradictions: Option<ContradictionConfig>,
}

/// The support lines of one report's findings.
pub(crate) struct ReportSupport<'a> {
    sources: &'a [Source],
    inputs: &'a SupportInputs,
    /// Opposing claims of the sources; `None` when they were not looked for.
    opposing: Option<Vec<ContradictionEdge>>,
    /// The words and the print of each source met so far, by its number.
    read: HashMap<usize, (HashSet<String>, TextPrint)>,
}

impl<'a> ReportSupport<'a> {
    /// Prepare the lines for findings that cite `sources` as `[#n]`.
    pub(crate) fn new(sources: &'a [Source], inputs: &'a SupportInputs) -> Self {
        let texts = sources.iter().filter(|source| source.has_body()).count();
        // The claims are read again, not taken from the report's graph: that
        // keeps one subject for each pair of sources and was made before the
        // gap-fill pages were added, so it cannot show that there is none.
        let opposing = inputs
            .contradictions
            .as_ref()
            .filter(|config| texts >= 2 && !config.dimensions.is_empty())
            .map(|config| opposing_claims(sources, config));
        Self {
            sources,
            inputs,
            opposing,
            read: HashMap::new(),
        }
    }

    /// The line of `finding`, which is as the report shows it but without the
    /// list of sources that the report adds.
    pub(crate) fn line(&mut self, finding: &str) -> String {
        let statement = statement(finding);
        let words = KeywordVerifier::words(&statement);
        let mut cited = cited_indices(finding);
        cited.retain(|n| *n <= self.sources.len());
        // The other side of a contradiction need not be cited.
        let about: Vec<&ContradictionEdge> = self
            .opposing
            .iter()
            .flatten()
            .filter(|edge| self.speaks_of(&statement, edge))
            .collect();
        let ends = about
            .iter()
            .flat_map(|edge| [edge.claim_a.source_index, edge.claim_b.source_index]);
        for n in cited.iter().copied().chain(ends) {
            let body = self.sources[n - 1].body().unwrap_or_default();
            self.read.entry(n).or_insert_with(|| {
                let words = KeywordVerifier::words(body).into_iter().collect();
                (words, TextPrint::of(body))
            });
        }
        let covers = |n: &usize| {
            self.read
                .get(n)
                .is_some_and(|(source, _)| KeywordVerifier::supported_by(&words, source))
        };
        let covering: Vec<usize> = cited.iter().copied().filter(covers).collect();

        let sites: Vec<(usize, String)> = covering
            .iter()
            .filter(|n| self.is_web(**n))
            .map(|n| (*n, site_of(self.sources[n - 1].path_or_url())))
            .collect();
        let pages: Vec<SupportPage<'_>> = sites
            .iter()
            .filter_map(|(n, site)| {
                Some(SupportPage {
                    site,
                    site_type: type_of(&self.inputs.site_types, site),
                    text: &self.read.get(n)?.1,
                })
            })
            .collect();
        // Both sides must cover the finding: a page about something else can use
        // an opposite word too.
        let conflict = self.opposing.as_ref().map(|_| {
            about.iter().any(|edge| {
                let ends = [edge.claim_a.source_index, edge.claim_b.source_index];
                ends.iter().any(|n| covering.contains(n)) && ends.iter().all(covers)
            })
        });
        match support(&pages, false, conflict) {
            Some(support) => support_line(&support),
            None if !cited.is_empty() && !cited.iter().any(|n| self.is_web(*n)) => {
                PROJECT_FILES_ONLY.to_string()
            }
            None => NO_PAGE.to_string(),
        }
    }

    fn is_web(&self, n: usize) -> bool {
        matches!(self.sources.get(n - 1), Some(Source::Web { .. }))
    }

    /// Whether `statement` itself says something about the subject on which the
    /// two sources of `edge` disagree.
    fn speaks_of(&self, statement: &str, edge: &ContradictionEdge) -> bool {
        let spaced = |text: &str| {
            let text = text.to_lowercase();
            let words = text.split(|c: char| !c.is_alphanumeric());
            let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
            words.join(" ")
        };
        let statement = format!(" {} ", spaced(statement));
        let says = |words: &str| {
            let words = spaced(words);
            !words.is_empty()
                && (statement.contains(&format!(" {words} "))
                    || statement.contains(&format!(" {words}s ")))
        };
        let config = self.inputs.contradictions.as_ref();
        config
            .into_iter()
            .flat_map(|config| &config.dimensions)
            .filter(|dimension| dimension.keyword == edge.dimension)
            .any(|dimension| {
                says(&dimension.keyword)
                    || dimension.positives.iter().any(|words| says(words))
                    || dimension.negatives.iter().any(|words| says(words))
            })
    }
}

/// What `finding` says about its subject: its text without the labels, the
/// paragraphs that list sources and the one that names other findings. Their
/// words are in many pages, whatever the finding is about.
fn statement(finding: &str) -> String {
    static LABEL: OnceLock<Regex> = OnceLock::new();
    let label = LABEL.get_or_init(|| {
        let label = Regex::new(r"\*\*([-A-Za-z/\s]+):\*\*");
        label.expect("valid regex") // no-panic-ok: constant regex
    });
    let mut out = String::new();
    let mut from = 0;
    let mut keep = true;
    for found in label.captures_iter(finding) {
        let (Some(whole), Some(name)) = (found.get(0), found.get(1)) else {
            continue;
        };
        if keep {
            out.push_str(&finding[from..whole.start()]);
            out.push('\n');
        }
        from = whole.end();
        let name = name.as_str().trim().to_lowercase();
        keep = !name.starts_with("source") && !name.starts_with("cross-reference");
    }
    if keep {
        out.push_str(&finding[from..]);
    }
    out
}

/// `text` without the support scores that a model made up.
///
/// A model that wrote one would put a score of its own beside the real one, so
/// this is applied to a finding before the report adds the real line. A reader
/// of the report uses it to leave the real line out.
///
/// The text is read line by line, and a sentence never goes on over the end of
/// its line. A line of a fenced code block stays as it is. So does a table row,
/// but for a cell that is no more than a label with its score, which is emptied.
/// In every other line, each sentence that names "source support" is judged on
/// its own, by its plain text. It is a cited one when a citation is in it or
/// later on its line:
///
/// - with a score out of ten and no citation, it goes;
/// - with both, it goes when it is no more than a label and its score, also
///   with a rating such as "(high)" after it. From other words after the score
///   only label and score are cut, and only when a bracket, a dash, a full stop
///   or the end of the label's bold text parts them: "7/10 farms" is a finding;
/// - without a score, it goes when it opens with a bold label and a colon or a
///   dash, or, if it has no citation, when a bold label opens its line. A cited
///   one loses the label only, unless the rest is the label's value. A label
///   alone on its line takes its value along: the next line that is not blank,
///   when that is a score, a word such as "high" or a count of sites;
/// - without a score and a citation, it goes from a bold label with a word in
///   brackets on, such as `**Source support (high)**`.
///
/// After a score that goes, the sentences of a real support line go too. Every
/// other sentence stays whole, and a text that does not name source support
/// comes back as it is: to lose what a finding says is worse than to show an
/// odd phrase. The time grows with the length of `text`.
///
/// Public so that the rule can be tested from the crate's `tests/` tree.
#[doc(hidden)]
#[must_use]
pub fn without_support_lines(text: &str) -> String {
    if !can_name_support(text) {
        return text.to_string();
    }
    let words = ClaimWords::get();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut kept: Vec<Cow<'_, str>> = Vec::with_capacity(lines.len());
    let mut fence = None;
    // The line above, not counting blank ones, was a label alone.
    let mut value_is_next = false;
    for (at, full) in lines.iter().enumerate() {
        // The line end of Windows is no part of a sentence.
        let (line, line_end) = match full.strip_suffix('\r') {
            Some(line) => (line, "\r"),
            None => (*full, ""),
        };
        if line.trim().is_empty() {
            kept.push(Cow::Borrowed(full));
            continue;
        }
        let is_value = std::mem::take(&mut value_is_next);
        if words.is_fixed(line, &mut fence) {
            let row = fence.is_none().then(|| words.without_cell_claims(line));
            kept.push(match row.flatten() {
                Some(row) => Cow::Owned(format!("{row}{line_end}")),
                None => Cow::Borrowed(full),
            });
            continue;
        }
        let is_last = at + 1 == lines.len();
        if is_value && words.is_value(line) {
            drop_line(&mut kept, is_last);
            continue;
        }
        if !words.names_support(&words.plain(line)) {
            kept.push(Cow::Borrowed(full));
            continue;
        }
        let under = lines.get(at + 1).map(|next| next.trim_end_matches('\r'));
        let (left, label_alone) = words.without_claims(line, under);
        value_is_next = label_alone;
        match left {
            Some(left) if left.len() == line.len() => kept.push(Cow::Borrowed(full)),
            Some(left) => kept.push(Cow::Owned(format!("{left}{line_end}"))),
            None => drop_line(&mut kept, is_last),
        }
    }
    kept.join("\n")
}

/// Takes a line out of a text of which `kept` is left so far. The last line of
/// a text has no line end of its own, and takes the one before it along.
fn drop_line(kept: &mut [Cow<'_, str>], is_last: bool) {
    if let (true, Some(above)) = (is_last, kept.last_mut())
        && let Some(without) = above.strip_suffix('\r')
    {
        *above = Cow::Owned(without.to_string());
    }
}

/// What [`ClaimWords::judge`] finds a sentence to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// The finding's own words.
    No,
    /// A made-up score.
    Score,
    /// A made-up label without a score.
    Label,
    /// The same, of this length, before words of the finding.
    LabelOnly(usize),
    /// A made-up rating from this place of the sentence on.
    From(usize),
}

/// Whether the word "support" can be in `text` once [`ClaimWords::plain`] has
/// taken the markup out, which can stand between its letters. Most findings do
/// not have it, and to look for it alone is much faster than to read each line.
fn can_name_support(text: &str) -> bool {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let word = WORD.get_or_init(|| {
        let letters = ["s", "u", "p", "p", "o", "r", "t"];
        let pattern = letters.join(&format!("(?:{MARKUP})*"));
        Regex::new(&format!("(?i){pattern}")).expect("valid regex") // no-panic-ok: constant regex
    });
    word.is_match(text)
}

/// Tags and signs of emphasis, as a pattern.
const MARKUP: &str = r"</?[a-z][^<>]*>|[*~`\\]";

/// The patterns that [`without_support_lines`] reads a finding with. Those for
/// plain text are for the result of [`ClaimWords::plain`].
struct ClaimWords {
    /// Raw: tags and signs of emphasis.
    markup: Regex,
    /// Raw: list, quote and heading marks and the label of a paragraph.
    lead: Regex,
    /// Raw: the end of a sentence, with closing marks and citations after it.
    stop: Regex,
    /// Raw: "Source support" as a bold label at the start.
    bold_label: Regex,
    /// Raw: the same with a colon or a dash.
    bold_label_with_value: Regex,
    /// Raw: "Source support" with a word in brackets, all in bold, after the
    /// sign in the group `mark`.
    bold_rating: Regex,
    /// Raw: a label with its score, before whatever follows.
    label_score: Regex,
    /// Raw: a dash that parts two phrases.
    dash: Regex,
    /// Raw: notes in brackets, citations too.
    brackets: Regex,
    /// Plain: words that only rate, or nothing.
    rating: Regex,
    /// Nothing but marks, and a list number.
    marks: Regex,
    /// Plain: the words at the start of a label, also after a number.
    opens_with_name: Regex,
    /// Plain: the words, with "open" in the group `open` when it is before them.
    name: Regex,
    /// Plain: the words as a label and nothing else.
    alone: Regex,
    /// Plain: the same, also with a word for how strong it is.
    label: Regex,
    /// Plain: the value of a label and nothing else.
    value: Regex,
    /// Raw: the fence that opens a code block, also after quote and list marks.
    fence: Regex,
    /// Plain: a score out of ten, in the group `score`.
    score: Regex,
    /// Plain: a citation.
    citation: Regex,
    /// Plain: a sentence that a support line has after its score.
    after_score: Regex,
}

impl ClaimWords {
    /// How far after a full stop the next sentence is looked at, in bytes, and
    /// how long a label with its value is at most.
    const AHEAD: usize = 96;

    fn get() -> &'static Self {
        const NAME: &str = r"source[\s-]+support";
        const QUALIFIERS: &str = r"(?:\s*(?:score|rating|level|\([^()]*\)))*";
        const BOLD_NAME: &str = concat!(
            r"(?P<mark>\*\*|__|<b>|<strong>)(?:[*_\s]|&nbsp;|<[a-z]+>)*(?:\d+[.)]\s*)?",
            r"source(?:[\s*_-]|&nbsp;)+support"
        );
        const STRENGTH: &str = "(?:high|strong|medium|moderate|low|weak|good|excellent|poor)";
        const SCORE: &str = r"(?:10(?:\.0+)?|\d(?:\.\d+)?)\s*(?:/|out\s+of)\s*10";
        const SITES: &str = r"\d+\s+(?:independent\s+)?(?:sites?|sources?)(?:\s+agree)?";
        // The words of `SiteType::label_for`.
        const TYPES: &str = "(?:government|academic|standards bod(?:y|ies)|news|specialist\
                             |compan(?:y|ies)|blogs?|forums?|unknown)";
        // The number of a list that stands inside the label.
        const NUMBER: &str = r"(?:\d+[.)]\W*)?";
        // Signs and tags between the words of a label.
        const SIGNS: &str = r"(?:[^\w<]|_|</?[a-z]+>|&nbsp;)*";
        const DASH: &str = r"(?:-(?:\W|$)|[\x{2013}\x{2014}])";
        // The end of bold text straight after the colon of a label.
        const CLOSERS: &str = r"(?:\*+|_+|</[a-z]+>)*";
        // These end a sentence without a space after them too.
        const WIDE_STOPS: &str = r"[\x{3002}\x{ff01}\x{ff1f}]+";
        const AFTER_STOP: &str =
            r#"(?:[*_)\]"'`]|</[a-z]+>)*(?:[ \t]*\[#[^\]]*\][.!?]?)*(?:[*_)]|</[a-z]+>)*"#;
        static WORDS: OnceLock<ClaimWords> = OnceLock::new();
        let regex = |pattern: &str| {
            let regex = Regex::new(&format!("(?i){pattern}"));
            regex.expect("valid regex") // no-panic-ok: constant regex
        };
        WORDS.get_or_init(|| Self {
            markup: regex(MARKUP),
            lead: regex(concat!(
                r"^\s*(?:(?:[-+*\x{2022}]|\[[ x]\]|#{1,6}|\d+\\?[.)]|\(\d+\)|[a-z][.)])\s+",
                r"|>\s*)*(?:\*\*[^*]+(?::\*\*|\*\*:)\s*)?"
            )),
            stop: regex(&format!(r"(?:[.!?]+|{WIDE_STOPS}){AFTER_STOP}")),
            bold_label: regex(&format!(
                r"^[*_\s]*?{BOLD_NAME}{QUALIFIERS}\s*(?:$|:|{DASH}|[*_]|</)"
            )),
            bold_label_with_value: regex(&format!(
                r"^[*_\s]*?{BOLD_NAME}{QUALIFIERS}\s*(?:[*_]|</[a-z]+>)*\s*(?::|{DASH}){CLOSERS}"
            )),
            bold_rating: regex(&format!(
                r"{BOLD_NAME}{QUALIFIERS}\s*\([^()]*\)\s*(?:[*_:]|</)"
            )),
            label_score: regex(&format!(
                r"^{SIGNS}(?:\d+[.)]{SIGNS})?source(?:[\s*_-]|&nbsp;)+support{QUALIFIERS}{SIGNS}{}",
                format_args!(
                    r"(?:{STRENGTH}{SIGNS})?{}[*_]*\s*(?:/|out\s+of)\s*[*_]*10",
                    r"(?:10(?:\.0+)?|\d(?:\.\d+)?)"
                )
            )),
            dash: regex(&format!(r"^{DASH}\s*")),
            brackets: regex(r"^(?:(?:\([^()]*\)|\[[^\[\]]*\])[\s,]*)+"),
            rating: regex(&format!(r"^\W*(?:(?:{STRENGTH}|{SITES})\b\W*)*$")),
            marks: regex(r"^\W*(?:(?:\d+|[a-z])\\?[.)\]])?\W*$"),
            opens_with_name: regex(&format!(r"^\W*{NUMBER}{NAME}\b")),
            name: regex(&format!(r"(?P<open>\bopen[\s-]+)?\b{NAME}\b")),
            alone: regex(&format!(r"^\W*{NUMBER}{NAME}{QUALIFIERS}\W*$")),
            label: regex(&format!(
                r"^\W*{NUMBER}{NAME}{QUALIFIERS}\W*(?:{STRENGTH}\W*)?$"
            )),
            value: regex(&format!(
                r"^\W*(?:(?:{STRENGTH}\W+)?{SCORE}|{STRENGTH}|{SITES})\W*$"
            )),
            fence: regex(r"^(?:\s|>|[-+*]\s|\d+[.)]\s)*(?P<run>`{3,}|~{3,})(?P<info>.*)$"),
            // A number from 0 to 10 that is no part of a longer number or of a
            // date, out of 10.
            score: regex(&format!(r"(?:^|[^\d./])(?P<score>{SCORE})")),
            citation: regex(r"\[#[^\]]*\]"),
            after_score: regex(&format!(
                r"^\W*(?:{}|no conflicting source found\.|a conflicting source was found\.)\W*$",
                format_args!(r"\d+ independent sites?: \d+ {TYPES}(?:, \d+ {TYPES})*\.")
            )),
        })
    }

    /// `raw` as a reader sees it, without markup. A `_` inside a word is part
    /// of a name in code, not a sign of emphasis.
    fn plain(&self, raw: &str) -> String {
        let text = raw.replace("&nbsp;", " ").replace('\u{a0}', " ");
        let text = self.markup.replace_all(&text, "");
        let mut plain = String::with_capacity(text.len());
        let mut before = None;
        let mut rest = text.chars().peekable();
        while let Some(c) = rest.next() {
            let in_word = before.is_some_and(char::is_alphanumeric)
                && rest.peek().is_some_and(|next| next.is_alphanumeric());
            plain.push(if c == '_' && !in_word { ' ' } else { c });
            before = Some(c);
        }
        plain
    }

    /// Whether `plain` names source support. "Open source support" is something
    /// else.
    fn names_support(&self, plain: &str) -> bool {
        self.name
            .captures_iter(plain)
            .any(|found| found.name("open").is_none())
    }

    /// The first score out of ten in `plain`. A date like 9/10/2024 has none.
    fn score_in<'t>(&self, plain: &'t str) -> Option<regex::Match<'t>> {
        let scores = self.score.captures_iter(plain);
        scores
            .filter_map(|found| found.name("score"))
            .find(|score| {
                let mut after = plain[score.end()..].chars();
                match (after.next(), after.next()) {
                    (Some('/'), _) => false,
                    (Some(more), _) if more.is_ascii_alphanumeric() => false,
                    (Some('.'), Some(digit)) => !digit.is_ascii_digit(),
                    _ => true,
                }
            })
    }

    /// Whether `plain` is the label with its value, a score or a word such as
    /// "high", and nothing else but citations.
    fn is_label_value(&self, plain: &str) -> bool {
        let plain = self.citation.replace_all(plain, "");
        match self.score_in(&plain) {
            Some(score) => {
                self.label.is_match(&plain[..score.start()])
                    && !plain[score.end()..].contains(char::is_alphanumeric)
            }
            None => self.label.is_match(&plain),
        }
    }

    /// What the cited sentence `raw` is, which has a score: its label and score
    /// are made up when what follows them cannot be what the score counts.
    fn made_up_score(&self, raw: &str) -> Claim {
        let Some(found) = self.label_score.find(raw) else {
            return Claim::No;
        };
        let after = &raw[found.end()..];
        let only_rates = |text: &str| {
            let plain = self.plain(text);
            self.rating.is_match(&self.citation.replace_all(&plain, ""))
        };
        if only_rates(after) {
            return Claim::Score;
        }
        let ends_label = after.starts_with("**") && found.as_str().matches("**").count() % 2 == 1;
        let rest = after.trim_start_matches(|c: char| matches!(c, '*' | '_') || c.is_whitespace());
        let notes = self.brackets.find(rest).map_or("", |notes| notes.as_str());
        let behind = &rest[notes.len()..];
        let dash = self.dash.find(behind).map_or(0, |dash| dash.end());
        let parted = if dash > 0 {
            // "7/10 - 8/10" is a range.
            self.score_in(&behind[dash..])
                .is_none_or(|score| score.start() > 0)
        } else {
            (!notes.is_empty() && (behind.is_empty() || behind.starts_with('.')))
                || (ends_label && !behind.starts_with(char::is_lowercase))
        };
        let left = if only_rates(notes) {
            &behind[dash..]
        } else {
            rest
        };
        if parted {
            Claim::LabelOnly(raw.len() - left.len())
        } else {
            Claim::No
        }
    }

    /// The table row `line` without the made-up scores that fill a cell, or
    /// `None` when it has none. In a row with code or a `|` that is text, a
    /// cell cannot be told for sure.
    fn without_cell_claims(&self, line: &str) -> Option<String> {
        if line.contains('`') || line.contains(r"\|") || !self.names_support(&self.plain(line)) {
            return None;
        }
        let is_claim = |cell: &str| {
            let plain = self.plain(cell);
            self.score_in(&plain).is_some()
                && (self.is_label_value(&plain) || self.made_up_score(cell) == Claim::Score)
        };
        let cells: Vec<&str> = line.split('|').collect();
        let left: Vec<&str> = cells
            .iter()
            .map(|cell| if is_claim(cell) { " " } else { cell })
            .collect();
        (left != cells).then(|| left.join("|"))
    }

    /// Whether `line` is one that is not read as sentences: a line of a fenced
    /// code block, with its fences, or a table row. `fence` is the sign and the
    /// length of the fence of the open block, and is kept up to date.
    ///
    /// Every line with a `|` counts as a table row: a row needs no `|` at its
    /// start, and to keep its words is the safe side.
    fn is_fixed(&self, line: &str, fence: &mut Option<(char, usize)>) -> bool {
        let Some((sign, length)) = *fence else {
            *fence = self.fence.captures(line).and_then(|found| {
                let (run, info) = (found.name("run")?.as_str(), found.name("info")?.as_str());
                let sign = run.chars().next()?;
                // The word after a fence of backticks has none of them.
                (!info.contains(sign) || sign == '~').then_some((sign, run.len()))
            });
            return fence.is_some() || line.contains('|');
        };
        // The closing fence is as long as the opening one or longer, and has
        // nothing after it.
        let rest = line.trim_start_matches(|c: char| c.is_whitespace() || c == '>');
        let closing = rest.trim_end().trim_start_matches(sign);
        if closing.is_empty() && rest.trim_end().len() >= length {
            *fence = None;
        }
        true
    }

    /// Where a made-up rating without a score starts in `raw`.
    fn rating_in(&self, raw: &str) -> Option<usize> {
        // How many `**` and `__` are before the place that was looked at last:
        // every second one closes bold text.
        let (mut stars, mut lines, mut counted_to) = (0, 0, 0);
        for found in self.bold_rating.captures_iter(raw) {
            let Some(mark) = found.name("mark") else {
                continue;
            };
            stars += raw[counted_to..mark.start()].matches("**").count();
            lines += raw[counted_to..mark.start()].matches("__").count();
            counted_to = mark.start();
            let opens = match mark.as_str() {
                "**" => stars % 2 == 0,
                "__" => lines % 2 == 0,
                _ => true,
            };
            if opens {
                return Some(mark.start());
            }
        }
        None
    }

    /// What the sentence `raw` is. `opens` says that it is the first of its
    /// line, and `cited` that a citation is in it, later on its line, or in
    /// the line under it when it goes on there.
    fn judge(&self, raw: &str, plain: &str, opens: bool, cited: bool) -> Claim {
        if self.score_in(plain).is_some() {
            return if !cited || self.is_label_value(plain) {
                Claim::Score
            } else {
                self.made_up_score(raw)
            };
        }
        if let Some(label) = self.bold_label_with_value.find(raw) {
            let rest = self.plain(&raw[label.end()..]);
            let rest = self.citation.replace_all(&rest, "");
            let is_value = self.value.is_match(&rest) || !rest.contains(char::is_alphanumeric);
            return if !cited || is_value {
                Claim::Label
            } else {
                Claim::LabelOnly(label.end())
            };
        }
        if cited {
            Claim::No
        } else if opens && self.bold_label.is_match(raw) {
            Claim::Label
        } else {
            self.rating_in(raw).map_or(Claim::No, Claim::From)
        }
    }

    /// `line` without its made-up claims, or nothing when only marks are left,
    /// and whether a label that stood alone on it was taken out. `under` is the
    /// next line.
    fn without_claims(&self, line: &str, under: Option<&str>) -> (Option<String>, bool) {
        let lead = self.lead_of(line);
        let body = &line[lead..];
        let sentences = self.sentences(body);
        let mut left = String::with_capacity(line.len());
        left.push_str(&line[..lead]);
        let mut kept_to = 0;
        let mut cut = |left: &mut String, from: usize, to: usize| {
            let kept = &body[kept_to..from];
            // The space before a sentence goes with the one that was cut.
            left.push_str(if kept_to == 0 {
                kept
            } else {
                kept.trim_start()
            });
            kept_to = to;
        };
        let last_citation = body.rfind("[#");
        let mut label_alone = false;
        let mut after_score = false;
        for (at, &(start, end)) in sentences.iter().enumerate() {
            let raw = &body[start..end];
            let plain = self.plain(raw);
            if !self.names_support(&plain) {
                // The rest of a copied support line.
                after_score &= self.after_score.is_match(&plain);
                if after_score {
                    cut(&mut left, start, end);
                }
                continue;
            }
            let is_last = at + 1 == sentences.len();
            let cited = last_citation.is_some_and(|citation| citation >= start)
                || (is_last && under.is_some_and(|under| self.goes_on(&plain, under)));
            let claim = self.judge(raw, &plain, at == 0, cited);
            after_score = claim == Claim::Score;
            match claim {
                Claim::No => {}
                Claim::Score => cut(&mut left, start, end),
                Claim::Label => {
                    cut(&mut left, start, end);
                    label_alone = sentences.len() == 1 && self.alone.is_match(&plain);
                }
                Claim::LabelOnly(length) => cut(&mut left, start, start + length),
                Claim::From(rating) => cut(&mut left, start + rating, end),
            }
        }
        if kept_to == 0 {
            return (Some(line.to_string()), false);
        }
        left.push_str(body[kept_to..].trim_start());
        let left = left.trim_end();
        // A list or quote mark without its text is no line.
        let left = (!self.marks.is_match(left)).then(|| left.to_string());
        (left, label_alone)
    }

    /// Whether the sentence `plain` has no full stop and goes on in the line
    /// `under` it, which has a citation. It is then part of a cited sentence,
    /// and such a sentence is never cut in part.
    fn goes_on(&self, plain: &str, under: &str) -> bool {
        let ends = plain
            .trim_end()
            .ends_with(['.', '!', '?', '\u{3002}', '\u{ff01}', '\u{ff1f}']);
        let first = under.chars().next();
        !ends
            && first.is_some_and(char::is_lowercase)
            && !under.contains('|')
            && under.contains("[#")
    }

    /// Whether `line` is no more than the value of the label above it: a
    /// score, a word such as "high" or a count of sites, without a list, quote
    /// or heading mark.
    fn is_value(&self, line: &str) -> bool {
        let lead = self.lead.find(line).map_or(0, |lead| lead.end());
        line[..lead].trim().is_empty() && self.value.is_match(&self.plain(line))
    }

    /// The sentences of `body`, a line without its lead, as the places where
    /// they start and end.
    fn sentences(&self, body: &str) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        let mut start = line_indent(body);
        for stop in self.stop.find_iter(body) {
            let before = &body[start..stop.start()];
            if self.is_end(before, stop.as_str(), &body[stop.end()..]) {
                found.push((start, stop.end()));
                start = stop.end() + line_indent(&body[stop.end()..]);
            }
        }
        if start < body.len() {
            found.push((start, start + body[start..].trim_end().len()));
        }
        found
    }

    /// The length of the marks and the paragraph label that `line` starts with.
    fn lead_of(&self, line: &str) -> usize {
        let lead = self.lead.find(line).map_or(0, |lead| lead.end());
        let label = line[..lead]
            .rfind("**")
            .and_then(|end| line[..end].rfind("**"));
        // When the label is the claim itself, only the marks before it count. A
        // label with other words before these is one of the finding.
        label
            .filter(|&label| {
                self.opens_with_name
                    .is_match(&self.plain(&line[label..lead]))
            })
            .unwrap_or(lead)
    }

    /// Whether a sentence ends at `stop`, between `before` and `after`. In
    /// doubt it does not: a longer sentence is judged as one.
    fn is_end(&self, before: &str, stop: &str, after: &str) -> bool {
        if after.trim().is_empty() || !stop.starts_with(['.', '!', '?']) {
            return true;
        }
        // Not inside a number, a name or an address.
        if !after.starts_with(char::is_whitespace) {
            return false;
        }
        // Not after the number of a label.
        if before.len() <= Self::AHEAD && self.marks.is_match(&format!("{before}{stop}")) {
            return false;
        }
        // A label with its value is a sentence, whatever comes after it.
        if before.len() <= Self::AHEAD && self.is_label_value(&self.plain(before)) {
            return true;
        }
        let mut ahead = after.len().min(Self::AHEAD);
        while !after.is_char_boundary(ahead) {
            ahead -= 1;
        }
        let after = self.plain(&after[..ahead]);
        let named = self
            .name
            .find(&after)
            .is_some_and(|name| !after[..name.start()].contains(char::is_alphanumeric));
        if named {
            return true;
        }
        let word = before.split_whitespace().next_back().unwrap_or_default();
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        let is_initial = word.len() == 1 && word.starts_with(|c: char| c.is_ascii_uppercase());
        let next = after.chars().find(|c| c.is_alphanumeric());
        let goes_on = next.is_none_or(char::is_lowercase);
        !(goes_on
            || (is_initial && next.is_some_and(char::is_uppercase))
            || SENTENCE_ABBREVIATIONS.contains(&word.to_lowercase().as_str()))
    }
}

/// The length of the space at the start of `text`.
fn line_indent(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

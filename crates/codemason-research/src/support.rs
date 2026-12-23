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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use regex::Regex;
use rustc_hash::{FxHashSet, FxHasher};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contradiction::{ContradictionConfig, ContradictionEdge, opposing_claims};
use crate::document::SENTENCE_ABBREVIATIONS;
use crate::domain_filter::host_matches;
use crate::polarity::cited_indices;
use crate::recipe::evidence::{clean_value, fenced, site_of};
use crate::recipe::model::{REPLY_RULES, RecipeModel, index};
use crate::source::Source;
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

    /// The type a model's word stands for.
    fn from_word(word: &Value) -> Self {
        let word = word.as_str().unwrap_or_default().trim().to_lowercase();
        // INTENTIONAL: anything but a known word is an unknown type.
        serde_json::from_value(Value::String(word)).unwrap_or_default()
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
    let mut types = BTreeMap::new();
    let mut open: BTreeMap<&str, (usize, Vec<String>)> = BTreeMap::new();
    for page in pages.iter().filter(|page| !page.site.is_empty()) {
        if let Some(kind) = site_type_by_rule(&page.site) {
            types.insert(page.site.clone(), kind);
            continue;
        }
        types.insert(page.site.clone(), SiteType::Unknown);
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
    let mut answers: BTreeMap<&str, SiteType> = BTreeMap::new();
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
                    *known = SiteType::Unknown;
                }
            })
            .or_insert(kind);
    }
    for (site, kind) in answers {
        types.insert(site.to_string(), kind);
    }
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
    let mut groups: Vec<Vec<SupportPage<'_>>> = Vec::new();
    for page in pages.iter().filter(|page| !page.site.is_empty()) {
        let mut group = vec![*page];
        groups.retain_mut(|other| {
            let same = other
                .iter()
                .any(|known| known.site == page.site || known.text.is_copy_of(page.text));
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
        let best = group.iter().map(|page| page.site_type).reduce(|a, b| {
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
    format!(
        "**Source support: {}/10.** {total} independent {}: {}.{conflict}",
        support.score,
        if total == 1 { "site" } else { "sites" },
        kinds.join(", "),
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
/// Each sentence that names "source support" is judged on its own, by its plain
/// text:
///
/// - with a score out of ten and no citation, it goes;
/// - with both, it goes only when it is no more than a label and its score;
/// - without a score, it goes when it opens with a bold label and a colon or a
///   dash, or, if it has no citation, when any bold label opens its line. A label
///   alone on its line takes its value along;
/// - without a score and a citation, it goes from a bold label with a word in
///   brackets on, such as `**Source support (high)**`.
///
/// Every other sentence stays whole: to lose what a finding says is worse than
/// to show an odd phrase.
pub(crate) fn without_support_lines(text: &str) -> String {
    /// Stands for a sentence that is taken out, until its line is tidied.
    const CUT: char = '\0';

    let words = ClaimWords::get();
    if !words.names_support(&words.plain(text)) {
        return text.to_string();
    }
    let sentences = words.sentences(text);
    let mut out = String::with_capacity(text.len());
    let mut kept_to = 0;
    for (sentence, claim) in sentences.iter().zip(words.judge(text, &sentences)) {
        if let Some(start) = claim {
            out.push_str(&text[kept_to..start]);
            out.push(CUT);
            kept_to = sentence.end;
        }
    }
    out.push_str(&text[kept_to..]);

    let tidy = |line: &str| {
        let mut parts = line.split(CUT);
        let mut tidied = parts.next().unwrap_or_default().to_string();
        for part in parts {
            tidied.push_str(part.trim_start());
        }
        // A list or quote mark without its text.
        if words.marks.is_match(&tidied) {
            String::new()
        } else {
            tidied.trim_end().to_string()
        }
    };
    let lines = out.split('\n').map(|line| {
        if line.contains(CUT) {
            tidy(line)
        } else {
            line.to_string()
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Where a sentence is in a text, without list marks or a paragraph label.
#[derive(Debug, Clone, Copy)]
struct Sentence {
    start: usize,
    end: usize,
    /// Whether it is the first of its line.
    opens: bool,
}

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
    /// Nothing but marks, and a list number.
    marks: Regex,
    /// Plain: the words, with "open" in the group `open` when it is before them.
    name: Regex,
    /// Plain: the words as a label and nothing else.
    alone: Regex,
    /// Plain: the same with a colon and more.
    named_value: Regex,
    /// Plain: a score out of ten.
    score: Regex,
    /// Plain: what a support line says after its score.
    sites: Regex,
}

impl ClaimWords {
    fn get() -> &'static Self {
        const NAME: &str = r"source[\s-]+support";
        const QUALIFIERS: &str = r"(?:\s*(?:score|rating|level|\([^()]*\)))*";
        const BOLD_NAME: &str = r"(?P<mark>\*\*|__|<b>|<strong>)(?:[*_\s]|&nbsp;|<[a-z]+>)*source(?:[\s*_-]|&nbsp;)+support";
        const DASH: &str = r"(?:-(?:\W|$)|[\x{2013}\x{2014}])";
        static WORDS: OnceLock<ClaimWords> = OnceLock::new();
        let regex = |pattern: &str| {
            let regex = Regex::new(&format!("(?i){pattern}"));
            regex.expect("valid regex") // no-panic-ok: constant regex
        };
        WORDS.get_or_init(|| Self {
            markup: regex(r"</?[a-z][^<>]*>|[*~`\\]"),
            lead: regex(r"^\s*(?:(?:[-+*]|#{1,6}|\d+[.)])\s+|>\s*)*(?:\*\*[^*]+(?::\*\*|\*\*:)\s*)?"),
            stop: regex(
                r#"[.!?]+(?:[*_)\]"'`]|</[a-z]+>)*(?:[ \t]*\[#\d+\??\][.!?]?)*(?:[*_)]|</[a-z]+>)*"#,
            ),
            bold_label: regex(&format!(
                r"^[*_\s]*?{BOLD_NAME}{QUALIFIERS}\s*(?:$|:|{DASH}|[*_]|</)"
            )),
            bold_label_with_value: regex(&format!(
                r"^[*_\s]*?{BOLD_NAME}{QUALIFIERS}\s*(?:[*_]|</[a-z]+>)*\s*(?::|{DASH})"
            )),
            bold_rating: regex(&format!(
                r"{BOLD_NAME}{QUALIFIERS}\s*\([^()]*\)\s*(?:[*_:]|</)"
            )),
            marks: regex(r"^\W*(?:\d+[.)])?\W*$"),
            name: regex(&format!(r"(?P<open>\bopen[\s-]+)?\b{NAME}\b")),
            alone: regex(&format!(r"^\W*{NAME}{QUALIFIERS}\W*$")),
            named_value: regex(&format!(r"^\W*{NAME}\b[^:]*:")),
            score: regex(r"\d+(?:\.\d+)?\s*(?:/|out\s+of)\s*10\b"),
            sites: regex(r"^\W*(?:\d+ independent sites?|(?:no|a) conflicting source)\b"),
        })
    }

    /// `raw` as a reader sees it, without markup.
    fn plain(&self, raw: &str) -> String {
        let text = raw.replace("&nbsp;", " ").replace('\u{a0}', " ");
        self.markup.replace_all(&text, "").replace('_', " ")
    }

    /// Whether `plain` names source support. "Open source support" is something
    /// else.
    fn names_support(&self, plain: &str) -> bool {
        self.name
            .captures_iter(plain)
            .any(|found| found.name("open").is_none())
    }

    /// Whether `plain` begins a new statement with the words, in a case that
    /// the middle of a sentence does not have.
    fn starts_with_name(&self, plain: &str) -> bool {
        let plain = plain.trim_start_matches(|c: char| !c.is_alphanumeric());
        plain.starts_with('S') && self.name.find(plain).is_some_and(|name| name.start() == 0)
    }

    /// The first score out of ten in `plain`. A date like 9/10/2024 has none.
    fn score_in<'t>(&self, plain: &'t str) -> Option<regex::Match<'t>> {
        self.score.find_iter(plain).find(|score| {
            !plain[..score.start()].ends_with('/') && !plain[score.end()..].starts_with('/')
        })
    }

    /// Whether `plain` is the label with a score and nothing else but citations.
    fn is_scored_label(&self, plain: &str) -> bool {
        static CITATION: OnceLock<Regex> = OnceLock::new();
        let citation = CITATION.get_or_init(|| {
            Regex::new(r"\[#\d+\??\]").expect("valid regex") // no-panic-ok: constant regex
        });
        self.score_in(plain).is_some_and(|score| {
            let rest = citation.replace_all(&plain[score.end()..], "");
            self.alone.is_match(&plain[..score.start()]) && !rest.contains(char::is_alphanumeric)
        })
    }

    /// Where a made-up rating without a score starts in `raw`.
    fn rating_in(&self, raw: &str) -> Option<usize> {
        self.bold_rating.captures_iter(raw).find_map(|found| {
            let mark = found.name("mark")?;
            // Every second `**` closes bold text.
            let opens = mark.as_str().starts_with('<')
                || raw[..mark.start()].matches(mark.as_str()).count() % 2 == 0;
            opens.then_some(mark.start())
        })
    }

    /// Where the made-up claim starts in each of the `sentences` of `text`. It
    /// goes on to the end of the sentence.
    fn judge(&self, text: &str, sentences: &[Sentence]) -> Vec<Option<usize>> {
        let raw = |at: usize| &text[sentences[at].start..sentences[at].end];
        let plain: Vec<String> = (0..sentences.len()).map(|at| self.plain(raw(at))).collect();
        let cited = |at: usize| plain[at].contains("[#");
        let whole = |at: usize| Some(sentences[at].start);
        let mut claims = vec![None; sentences.len()];
        for at in 0..sentences.len() {
            if !self.names_support(&plain[at]) {
                continue;
            }
            let scored = self.score_in(&plain[at]).is_some();
            let is_claim = match (scored, cited(at)) {
                (true, false) => true,
                (true, true) => self.is_scored_label(&plain[at]),
                (false, true) => self.bold_label_with_value.is_match(raw(at)),
                (false, false) => {
                    self.bold_label_with_value.is_match(raw(at))
                        || (sentences[at].opens && self.bold_label.is_match(raw(at)))
                }
            };
            if is_claim {
                claims[at] = whole(at);
            } else if !scored && !cited(at) && claims[at].is_none() {
                let rating = self.rating_in(raw(at));
                claims[at] = rating.map(|start| sentences[at].start + start);
            }
            let mut next = at + 1;
            if scored {
                // The rest of a copied support line.
                while claims[at].is_some()
                    && next < sentences.len()
                    && !cited(next)
                    && self.sites.is_match(&plain[next])
                {
                    claims[next] = whole(next);
                    next += 1;
                }
            } else if next < sentences.len() && !cited(next) && self.alone.is_match(&plain[at]) {
                let opens_with_score = self
                    .score_in(&plain[next])
                    .is_some_and(|score| self.marks.is_match(&plain[next][..score.start()]));
                let gap = &text[sentences[at].end..sentences[next].start];
                let is_under = sentences[next].opens && gap.trim_matches(' ') == "\n";
                if opens_with_score || (claims[at].is_some() && is_under) {
                    claims[at] = whole(at);
                    claims[next] = whole(next);
                }
            }
        }
        claims
    }

    /// The sentences of `text`. One can go on over the end of a line, but not
    /// over a blank line, a list mark or a label.
    fn sentences(&self, text: &str) -> Vec<Sentence> {
        let mut found: Vec<Sentence> = Vec::new();
        // The start of the sentence at hand, and whether it opens its line.
        let mut current: Option<(usize, bool)> = None;
        let mut close = |current: &mut Option<(usize, bool)>, end: usize| {
            if let Some((start, opens)) = current.take() {
                let end = start + text[start..end].trim_end().len();
                found.push(Sentence { start, end, opens });
            }
        };
        let mut line_start = 0;
        for line in text.split('\n') {
            let line_end = line_start + line.len();
            let lead = self.lead_of(line);
            let body = line_start + lead;
            let is_plain_line = line[..lead].trim().is_empty();
            if line.trim().is_empty()
                || !is_plain_line
                || current.is_some_and(|(start, _)| {
                    self.ends_at_line(&text[start..line_start], &text[body..line_end])
                })
            {
                close(&mut current, line_start);
            }
            if current.is_none() && body < line_end {
                current = Some((body, true));
            }
            for stop in self.stop.find_iter(&text[body..line_end]) {
                let (stop_start, stop_end) = (body + stop.start(), body + stop.end());
                let Some((start, _)) = current else { break };
                if self.is_end(&text[start..stop_start], &text[stop_end..]) {
                    close(&mut current, stop_end);
                    let next = stop_end + line_indent(&text[stop_end..line_end]);
                    current = (next < line_end).then_some((next, false));
                }
            }
            line_start = line_end + 1;
        }
        close(&mut current, text.len());
        found
    }

    /// The length of the marks and the paragraph label that `line` starts with.
    fn lead_of(&self, line: &str) -> usize {
        let lead = self.lead.find(line).map_or(0, |lead| lead.end());
        if self.names_support(&self.plain(&line[..lead])) {
            // The label is the claim itself: only the marks before it count.
            let label = line[..lead]
                .rfind("**")
                .and_then(|end| line[..end].rfind("**"));
            label.unwrap_or(0)
        } else {
            lead
        }
    }

    /// Whether the sentence `so_far` ends with its line, without a full stop,
    /// when `next` is the line under it.
    fn ends_at_line(&self, so_far: &str, next: &str) -> bool {
        let next = self.plain(next);
        if self.starts_with_name(&next) {
            return true;
        }
        let plain = self.plain(so_far);
        if self.alone.is_match(&plain) && self.bold_label.is_match(so_far) {
            return true;
        }
        let scored = self.is_scored_label(&plain)
            || (self.named_value.is_match(&plain) && self.score_in(&plain).is_some());
        scored && starts_upper(&next)
    }

    /// Whether a sentence ends at a stop between `before` and `after`.
    fn is_end(&self, before: &str, after: &str) -> bool {
        if after.trim().is_empty() {
            return true;
        }
        // Not inside a number, a name or an address.
        if !after.starts_with(char::is_whitespace) {
            return false;
        }
        let after = self.plain(
            after
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or(""),
        );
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
        let goes_on = after
            .chars()
            .find(|c| c.is_alphanumeric())
            .is_none_or(char::is_lowercase);
        !(goes_on
            || (is_initial && starts_upper(&after))
            || SENTENCE_ABBREVIATIONS.contains(&word.to_lowercase().as_str()))
    }
}

/// Whether the first letter or digit of `plain` is a capital letter.
fn starts_upper(plain: &str) -> bool {
    let first = plain.chars().find(|c| c.is_alphanumeric());
    first.is_some_and(char::is_uppercase)
}

/// The length of the space at the start of `text`.
fn line_indent(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

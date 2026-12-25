//! Text of Word (`.docx`) and PowerPoint (`.pptx`) files, as Markdown.
//!
//! The files come from the web and are not trusted. They are read in memory:
//! nothing is written to disk, and the name of a part is only looked up in the
//! package, never used as a path. Only the parts that hold text are opened, so
//! macros, embedded files and links to other files are not. Every read counts the
//! bytes it unpacks against a limit, whatever size the file claims. A document type
//! declaration is refused, so there are no entities to expand.
//!
//! Text is given as the file has it, and can hold Markdown or HTML of its own. A
//! caller that puts it into a document fences it, as it does with the text of a
//! web page. What a reader of the document does not see is left out: a file could
//! give a model instructions with it.
//!
//! Depends on `zip` for the package and `quick-xml` for its parts.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use thiserror::Error;
use zip::ZipArchive;
use zip::result::ZipError;

/// The most parts of a package. A deck of a thousand slides has about 5,000, and
/// the reader keeps a record of each.
pub const MAX_PARTS: usize = 10_000;

/// The most entries of ZIP directories in a file, counted before the reader makes
/// a record of each. Embedded workbooks bring their own, which are not parts.
const MAX_DIRECTORY_ENTRIES: usize = 50_000;

/// The most ends of a ZIP directory in the last [`DIRECTORY_END_SEARCH`] bytes. An
/// embedded file can bring its own, and the reader may try the directory of each.
const MAX_DIRECTORY_ENDS: usize = 100;

/// How much of the end of a file the reader searches for the end of the directory:
/// the record and the longest comment after it, rounded up.
const DIRECTORY_END_SEARCH: usize = 66 * 1024;

/// The most bytes that one part may unpack to: the text of a book is a few MiB of
/// XML.
pub const MAX_PART_BYTES: usize = 32 * 1024 * 1024;

/// The most bytes that all parts read may unpack to together. With the bytes read
/// from the package, which may not be more than the file has, it bounds the work
/// that goes on when the run that wanted the text has been stopped: what is done for
/// a paragraph, a cell or a link takes no longer than its own text is.
pub const MAX_UNPACKED_BYTES: usize = 64 * 1024 * 1024;

/// The deepest nesting of XML elements. A table in a text box in a table has
/// about 40 levels.
pub const MAX_XML_DEPTH: usize = 256;

/// The most bytes of text returned, far more than any reader of it uses. What
/// comes after is left out.
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// The longest title, in characters.
const MAX_TITLE_CHARS: usize = 200;

/// The most styles that a style may be based on in turn. Word allows ten; a
/// broken file can have a circle.
const MAX_STYLE_CHAIN: usize = 10;

/// The text of a Word or PowerPoint file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeText {
    /// The title on the document's first page or slide, else the one in its
    /// properties, else its first heading.
    pub title: Option<String>,
    /// The text, with headings, lists and tables as Markdown.
    pub markdown: String,
}

/// Why a file has no text to give. The messages are for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OfficeError {
    /// A file of Office 97 to 2003.
    #[error("the file is in an old Office format (such as .doc or .ppt), which cannot be read")]
    OldFormat,
    /// The file or a part of it is encrypted.
    #[error("the file has a password")]
    Password,
    /// The package or its XML cannot be read.
    #[error("the file is damaged")]
    Damaged,
    /// The file is past one of the limits on size.
    #[error("the file is too large to read")]
    TooLarge,
    /// The XML is nested deeper than [`MAX_XML_DEPTH`].
    #[error("the file is nested too deeply to read")]
    TooDeep,
    /// A part has a document type declaration, which no Office file has.
    #[error("the file has a document type declaration, which is not allowed in it")]
    Doctype,
    /// The file is something else.
    #[error("the file is not a Word or PowerPoint document")]
    NotADocument,
    /// The document has no text, only pictures for example.
    #[error("the file has no text")]
    NoText,
}

type Result<T> = std::result::Result<T, OfficeError>;

/// The two kinds of document read here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeKind {
    /// A Word document.
    Word,
    /// A PowerPoint presentation.
    Slides,
}

/// How a ZIP file begins.
const ZIP_START: &[u8] = b"PK\x03\x04";
/// How a file of Office 97 to 2003 begins, and one with a password.
const OLE_START: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";

/// Whether `bytes` begin as a ZIP or an old Office file does. What it is, only
/// reading it tells.
#[must_use]
pub fn may_be_office(bytes: &[u8]) -> bool {
    bytes.starts_with(ZIP_START) || bytes.starts_with(OLE_START)
}

/// Read a Word document: headings, paragraphs, lists and tables. Text deleted
/// with tracked changes is left out, and so are hidden text, headers, footnotes and
/// comments.
///
/// # Arguments
/// * `bytes` - the file.
///
/// # Errors
/// [`OfficeError`] says why the file gives no text.
pub fn docx_text(bytes: &[u8]) -> Result<OfficeText> {
    let (package, main) = open(bytes)?;
    match main.kind {
        OfficeKind::Word => read_word(package, &main),
        OfficeKind::Slides => Err(OfficeError::NotADocument),
    }
}

/// Read a PowerPoint presentation: each slide, in the order of the show, under
/// `## Slide N`, with its tables and speaker notes. Hidden slides and shapes are left
/// out.
///
/// # Arguments
/// * `bytes` - the file.
///
/// # Errors
/// [`OfficeError`] says why the file gives no text.
pub fn pptx_text(bytes: &[u8]) -> Result<OfficeText> {
    let (package, main) = open(bytes)?;
    match main.kind {
        OfficeKind::Slides => read_slides(package, &main),
        OfficeKind::Word => Err(OfficeError::NotADocument),
    }
}

/// Read a file that is a Word document or a PowerPoint presentation, as its
/// content says.
///
/// # Arguments
/// * `bytes` - the file.
///
/// # Returns
/// Which of the two it is, and its text.
///
/// # Errors
/// [`OfficeError`] says why the file gives no text.
pub fn office_text(bytes: &[u8]) -> Result<(OfficeKind, OfficeText)> {
    let (package, main) = open(bytes)?;
    let text = match main.kind {
        OfficeKind::Word => read_word(package, &main),
        OfficeKind::Slides => read_slides(package, &main),
    }?;
    Ok((main.kind, text))
}

// ---------------------------------------------------------------------------
// The package
// ---------------------------------------------------------------------------

/// The parts of a file, and how much of them was unpacked.
struct Package<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    /// How many packed bytes may still be read. Parts of an honest file do not
    /// overlap, so all of them together are no longer than the file.
    packed_left: u64,
    unpacked: usize,
}

impl Package<'_> {
    /// The text of the part `name`, or `None` when there is none.
    fn part(&mut self, name: &str) -> Result<Option<String>> {
        let Some(index) = self.zip.index_for_name(name) else {
            return Ok(None);
        };
        let part = self.zip.by_index(index).map_err(|e| zip_error(&e))?;
        // The reader takes no more than this size, whatever is there.
        let left = self.packed_left.checked_sub(part.compressed_size());
        self.packed_left = left.ok_or(OfficeError::TooLarge)?;
        let room = MAX_PART_BYTES.min(MAX_UNPACKED_BYTES - self.unpacked);
        let mut bytes = Vec::new();
        let read = part.take(room as u64 + 1).read_to_end(&mut bytes);
        if bytes.len() > room {
            return Err(OfficeError::TooLarge);
        }
        read.map_err(|_| OfficeError::Damaged)?;
        self.unpacked += bytes.len();
        Ok(Some(decode(&bytes)))
    }
}

fn zip_error(error: &ZipError) -> OfficeError {
    match error {
        ZipError::UnsupportedArchive(reason) if *reason == ZipError::PASSWORD_REQUIRED => {
            OfficeError::Password
        }
        // Also what later versions of `zip` add.
        _ => OfficeError::Damaged,
    }
}

/// The text in `bytes`: UTF-16 when it begins with the mark of that, else UTF-8.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().copied().map(unit).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// How often `wanted` is in `bytes`, counted up to one more than `most`.
fn count(bytes: &[u8], wanted: [u8; 4], most: usize) -> usize {
    let found = bytes.windows(4).filter(|at| *at == wanted);
    found.take(most + 1).count()
}

/// The part that holds the document, and the parts it needs.
struct Main {
    kind: OfficeKind,
    part: String,
    styles: Option<String>,
    properties: Option<String>,
}

/// Open the package and find its main part.
fn open(bytes: &[u8]) -> Result<(Package<'_>, Main)> {
    if bytes.starts_with(OLE_START) {
        // A file with a password is wrapped in the old format.
        let name: Vec<u8> = "EncryptedPackage"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let encrypted = bytes.windows(name.len()).any(|at| at == name);
        return Err(if encrypted {
            OfficeError::Password
        } else {
            OfficeError::OldFormat
        });
    }
    if !bytes.starts_with(ZIP_START) {
        return Err(OfficeError::NotADocument);
    }
    let tail = &bytes[bytes.len().saturating_sub(DIRECTORY_END_SEARCH)..];
    if count(bytes, *b"PK\x01\x02", MAX_DIRECTORY_ENTRIES) > MAX_DIRECTORY_ENTRIES
        || count(tail, *b"PK\x05\x06", MAX_DIRECTORY_ENDS) > MAX_DIRECTORY_ENDS
    {
        return Err(OfficeError::TooLarge);
    }
    let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| zip_error(&e))?;
    if zip.len() > MAX_PARTS {
        return Err(OfficeError::TooLarge);
    }
    let mut package = Package {
        zip,
        packed_left: bytes.len() as u64,
        unpacked: 0,
    };
    let types = package.part("[Content_Types].xml")?;
    let main = find_main(&types.ok_or(OfficeError::NotADocument)?)?;
    if package.zip.index_for_name(&main.part).is_none() {
        return Err(OfficeError::NotADocument);
    }
    Ok((package, main))
}

/// Find the parts in `[Content_Types].xml`: their names differ between programs.
fn find_main(types: &str) -> Result<Main> {
    let mut main = None;
    let mut styles = None;
    let mut properties = None;
    read_xml(types, &mut |node| {
        let Node::Start("Override", element) = node else {
            return;
        };
        let (Some(part), Some(kind)) = (attr(element, "PartName"), attr(element, "ContentType"))
        else {
            return;
        };
        let part = part.trim_start_matches('/').to_string();
        let kind = kind.to_ascii_lowercase();
        if kind.ends_with(".main+xml") && main.is_none() {
            // The second name is that of files with macros.
            if kind.contains("wordprocessingml.") || kind.contains("ms-word.") {
                main = Some((OfficeKind::Word, part));
            } else if kind.contains("presentationml.") || kind.contains("ms-powerpoint.") {
                main = Some((OfficeKind::Slides, part));
            }
        } else if kind.ends_with("wordprocessingml.styles+xml") {
            styles = Some(part);
        } else if kind.ends_with(".core-properties+xml") {
            properties = Some(part);
        }
    })?;
    let (kind, part) = main.ok_or(OfficeError::NotADocument)?;
    Ok(Main {
        kind,
        part,
        styles,
        properties,
    })
}

/// The part that `target` names, seen from the part `from`.
fn resolve(from: &str, target: &str) -> String {
    let folder = Folder::of(from);
    folder.name(&folder.find(target))
}

/// The folder of a part, split once: its name can be long, and many links can be
/// seen from it.
struct Folder<'a>(Vec<&'a str>);

/// A part seen from a [`Folder`]: how many of its steps lead there, and the rest of
/// the name. There is one for each part, whatever way a link takes to it.
type Found = (usize, String);

impl<'a> Folder<'a> {
    fn of(part: &'a str) -> Self {
        let mut steps: Vec<&str> = part.split('/').collect();
        steps.pop();
        Self(steps)
    }

    /// The part that `target` names. It takes no longer than `target` is.
    fn find(&self, target: &str) -> Found {
        let mut shared = if target.starts_with('/') {
            0
        } else {
            self.0.len()
        };
        let mut rest: Vec<&str> = Vec::new();
        for step in target.split('/') {
            match step {
                "" | "." => {}
                ".." => {
                    if rest.pop().is_none() {
                        shared = shared.saturating_sub(1);
                    }
                }
                step if rest.is_empty() && self.0.get(shared) == Some(&step) => shared += 1,
                step => rest.push(step),
            }
        }
        (shared, rest.join("/"))
    }

    fn name(&self, (shared, rest): &Found) -> String {
        let mut steps = self.0[..*shared].to_vec();
        if !rest.is_empty() {
            steps.push(rest);
        }
        steps.join("/")
    }
}

/// A link from one part to another in the same file.
struct Relation {
    id: String,
    kind: String,
    /// As written. [`resolve`] gives the part: only for a link that is used, as the
    /// name of the part it is seen from can be long.
    target: String,
}

/// The parts that `part` links to. Links to outside the file are left out.
fn relations(package: &mut Package<'_>, part: &str) -> Result<Vec<Relation>> {
    let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
    let list = resolve("", &format!("{folder}/_rels/{name}.rels"));
    let mut found = Vec::new();
    let Some(list) = package.part(&list)? else {
        return Ok(found);
    };
    read_xml(&list, &mut |node| {
        let Node::Start("Relationship", element) = node else {
            return;
        };
        let outside =
            attr(element, "TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("external"));
        let (id, kind) = (attr(element, "Id"), attr(element, "Type"));
        if let (Some(id), Some(kind), Some(target), false) =
            (id, kind, attr(element, "Target"), outside)
        {
            found.push(Relation { id, kind, target });
        }
    })?;
    Ok(found)
}

// ---------------------------------------------------------------------------
// XML
// ---------------------------------------------------------------------------

/// What [`read_xml`] meets. Names are without their prefix.
enum Node<'a> {
    Start(&'a str, &'a BytesStart<'a>),
    Text(&'a str),
    End(&'a str),
}

/// Read `xml` and give each element and text to `visit`. An empty element has a
/// start and an end.
fn read_xml(xml: &str, visit: &mut dyn FnMut(Node<'_>)) -> Result<()> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0;
    loop {
        match reader.read_event().map_err(|_| OfficeError::Damaged)? {
            Event::Start(element) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err(OfficeError::TooDeep);
                }
                visit(Node::Start(element.local_name().as_ref(), &element));
            }
            Event::End(element) => {
                depth -= 1;
                visit(Node::End(element.local_name().as_ref()));
            }
            Event::Text(text) => visit(Node::Text(&text.into_inner())),
            Event::CData(text) => visit(Node::Text(&text.into_inner())),
            Event::GeneralRef(name) => {
                // INTENTIONAL: a reference that means nothing here gives no text.
                if let Ok(Some(ch)) = name.resolve_char_ref() {
                    visit(Node::Text(ch.encode_utf8(&mut [0; 4])));
                } else if let Some(text) = resolve_predefined_entity(&name.into_inner()) {
                    visit(Node::Text(text));
                }
            }
            Event::DocType(_) => return Err(OfficeError::Doctype),
            Event::Empty(_) | Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
            Event::Eof if depth > 0 => return Err(OfficeError::Damaged),
            Event::Eof => return Ok(()),
        }
    }
}

/// The attribute `name`, whatever its prefix.
fn attr(element: &BytesStart<'_>, name: &str) -> Option<String> {
    find_attr(element, |key, _| key == name)
}

/// The first attribute that `wanted` takes, given its name and whether it has a
/// prefix.
fn find_attr(element: &BytesStart<'_>, wanted: impl Fn(&str, bool) -> bool) -> Option<String> {
    let mut attributes = element.attributes();
    // Looking for one given twice takes the square of their number.
    let found = attributes.with_checks(false).flatten().find(|attribute| {
        let (name, prefix) = attribute.key.decompose();
        wanted(name.as_ref(), prefix.is_some())
    })?;
    // INTENTIONAL: a value that cannot be read is none.
    found
        .normalized_value(XmlVersion::Implicit1_0)
        .ok()
        .map(|value| value.into_owned())
}

// ---------------------------------------------------------------------------
// Word
// ---------------------------------------------------------------------------

/// What a style says about the text that has it.
#[derive(Default, Clone, Copy)]
struct Style {
    /// The level of a heading, from 1.
    level: Option<usize>,
    is_title: bool,
    is_list: bool,
    /// Whether the text is hidden, if the style says so.
    is_hidden: Option<bool>,
}

impl Style {
    /// This style with what it leaves open taken from the one it is based on.
    fn or(self, base: Self) -> Self {
        Self {
            level: self.level.or(base.level),
            is_title: self.is_title || base.is_title,
            is_list: self.is_list || base.is_list,
            is_hidden: self.is_hidden.or(base.is_hidden),
        }
    }
}

/// The styles of a document. Each has its final values, so that a paragraph looks
/// its style up once, and no text of a style is read again for it.
#[derive(Default)]
struct Styles {
    by_id: HashMap<String, Style>,
    /// The style of a paragraph that names none.
    default: Style,
    /// Whether the document hides all text that does not say otherwise.
    is_hidden: bool,
}

impl Styles {
    fn read(xml: &str) -> Result<Self> {
        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut found: Vec<(Style, Option<String>)> = Vec::new();
        let mut is_open = false;
        let mut default = None;
        let mut is_hidden = false;
        read_xml(xml, &mut |node| match node {
            Node::Start("style", element) => {
                let id = attr(element, "styleId");
                is_open = id.is_some();
                if let Some(id) = id {
                    let is_default = attr(element, "default").is_some_and(|v| is_on(&v));
                    if is_default && attr(element, "type").as_deref() == Some("paragraph") {
                        default = Some(found.len());
                    }
                    ids.insert(id, found.len());
                    found.push((Style::default(), None));
                }
            }
            Node::End("style") => is_open = false,
            Node::Start("vanish", element) if !is_open => is_hidden = is_set(element),
            Node::Start(name, element) => {
                let Some((style, based_on)) = found.last_mut().filter(|_| is_open) else {
                    return;
                };
                if name == "vanish" {
                    style.is_hidden = Some(is_set(element));
                    return;
                }
                let value = attr(element, "val");
                match (name, value) {
                    // The name is in English whatever the language of the document.
                    ("name", Some(value)) => {
                        let value = value.to_ascii_lowercase();
                        style.is_title = value == "title";
                        let level = value.strip_prefix("heading ");
                        // INTENTIONAL: another name is that of no heading.
                        style.level = level.and_then(|level| level.parse().ok());
                    }
                    ("outlineLvl", Some(value)) => {
                        style.level = style.level.or_else(|| outline_level(&value));
                    }
                    ("basedOn", value) => *based_on = value,
                    ("numId", Some(value)) => style.is_list = value != "0",
                    _ => {}
                }
            }
            Node::Text(_) | Node::End(_) => {}
        })?;
        // Each id is looked up once here, and the chains are followed by number.
        let bases: Vec<Option<usize>> = found
            .iter()
            .map(|(_, based_on)| ids.get(based_on.as_ref()?).copied())
            .collect();
        let resolve = |at: usize| {
            let mut style = found[at].0;
            let mut base = bases[at];
            for _ in 1..MAX_STYLE_CHAIN {
                let Some(at) = base else { break };
                style = style.or(found[at].0);
                base = bases[at];
            }
            style
        };
        Ok(Self {
            default: default.map(resolve).unwrap_or_default(),
            by_id: ids.into_iter().map(|(id, at)| (id, resolve(at))).collect(),
            is_hidden,
        })
    }

    /// The style `id`, or nothing special when there is none.
    fn get(&self, id: &str) -> Style {
        self.by_id.get(id).copied().unwrap_or_default()
    }
}

/// Whether a value that turns something on or off turns it on.
fn is_on(value: &str) -> bool {
    !matches!(value, "0" | "false" | "off")
}

/// Whether an element that turns something on by being there does so.
fn is_set(element: &BytesStart<'_>) -> bool {
    attr(element, "val").is_none_or(|value| is_on(&value))
}

/// The level of a heading from its outline level: 9 is ordinary text.
fn outline_level(value: &str) -> Option<usize> {
    // INTENTIONAL: what is no number is no level.
    let level: usize = value.parse().ok()?;
    (level < 9).then_some(level + 1)
}

fn read_word(mut package: Package<'_>, main: &Main) -> Result<OfficeText> {
    let styles = match &main.styles {
        Some(part) => package.part(part)?,
        None => None,
    };
    let styles = Styles::read(styles.as_deref().unwrap_or_default())?;
    let document = package.part(&main.part)?.ok_or(OfficeError::Damaged)?;
    let mut text = TextReader::new(Shapes::All, &styles);
    read_xml(&document, &mut |node| text.visit(node))?;
    drop(document);
    let properties = properties_title(&mut package, main)?;
    let title = text.title.take().or(properties).or(text.heading.take());
    finish(title, &text.markdown())
}

/// The title in the document's properties, unless the program made it up.
fn properties_title(package: &mut Package<'_>, main: &Main) -> Result<Option<String>> {
    let Some(part) = &main.properties else {
        return Ok(None);
    };
    let Some(xml) = package.part(part)? else {
        return Ok(None);
    };
    let mut title = String::new();
    let mut inside = false;
    read_xml(&xml, &mut |node| match node {
        Node::Start(name, _) => inside = name == "title",
        Node::Text(text) if inside => title.push_str(text),
        Node::Text(_) => {}
        Node::End(_) => inside = false,
    })?;
    let made_up = ["PowerPoint Presentation", "Microsoft Word - "];
    let title = title.trim();
    let given = !title.is_empty() && !made_up.iter().any(|start| title.starts_with(start));
    Ok(given.then(|| title.to_string()))
}

fn finish(title: Option<String>, markdown: &str) -> Result<OfficeText> {
    if markdown.is_empty() {
        return Err(OfficeError::NoText);
    }
    let title = title.map(|title| one_line(&title));
    let end = markdown.floor_char_boundary(MAX_TEXT_BYTES);
    let cut = if end < markdown.len() {
        "\n\n[Content truncated]"
    } else {
        ""
    };
    Ok(OfficeText {
        title: title
            .map(|title| title.chars().take(MAX_TITLE_CHARS).collect())
            .filter(|title: &String| !title.is_empty()),
        markdown: format!("{}{cut}", &markdown[..end]),
    })
}

// ---------------------------------------------------------------------------
// PowerPoint
// ---------------------------------------------------------------------------

fn read_slides(mut package: Package<'_>, main: &Main) -> Result<OfficeText> {
    let show = package.part(&main.part)?.ok_or(OfficeError::Damaged)?;
    let mut order = Vec::new();
    let mut known = HashSet::new();
    read_xml(&show, &mut |node| {
        if let Node::Start("sldId", element) = node {
            // `id` is the slide's number, `r:id` the link to it.
            let id = find_attr(element, |name, prefixed| name == "id" && prefixed);
            // A show has each slide once. A made up one could repeat it forever.
            let is_new = id.as_ref().is_none_or(|id| known.insert(id.clone()));
            order.push(id.filter(|_| is_new));
        }
    })?;
    if known.len() > MAX_PARTS {
        return Err(OfficeError::TooLarge);
    }
    let links = relations(&mut package, &main.part)?;
    let links: HashMap<_, _> = links
        .into_iter()
        .map(|link| (link.id, link.target))
        .collect();
    let styles = Styles::default();
    let folder = Folder::of(&main.part);
    let mut read = HashSet::new();
    let mut title = None;
    let mut markdown = String::new();
    for (index, id) in order.iter().enumerate() {
        let Some(id) = id else {
            continue;
        };
        let found = folder.find(links.get(id).ok_or(OfficeError::Damaged)?);
        // Two ids can lead to one slide. Only one that is read gets its name.
        if read.contains(&found) {
            continue;
        }
        let part = &folder.name(&found);
        read.insert(found);
        let slide = package.part(part)?.ok_or(OfficeError::Damaged)?;
        let mut text = TextReader::new(Shapes::Slide, &styles);
        read_xml(&slide, &mut |node| text.visit(node))?;
        if text.is_hidden_slide {
            continue;
        }
        if index == 0 {
            title = text.title.take();
        }
        let mut found = text.markdown();
        let notes = relations(&mut package, part)?;
        let notes = notes.iter().find(|link| link.kind.ends_with("/notesSlide"));
        if let Some(notes) = notes
            && let Some(notes) = package.part(&resolve(part, &notes.target))?
        {
            let mut text = TextReader::new(Shapes::Notes, &styles);
            read_xml(&notes, &mut |node| text.visit(node))?;
            let notes = text.markdown();
            if !notes.is_empty() {
                found.push_str("\n\n### Speaker notes\n\n");
                found.push_str(&notes);
            }
        }
        // A slide of pictures only has nothing to read. The others keep their number,
        // and so they do after a hidden one.
        if !found.is_empty() {
            markdown.push_str(&format!("## Slide {}\n\n{}\n\n", index + 1, found.trim()));
        }
        if markdown.len() > MAX_TEXT_BYTES {
            break;
        }
    }
    let properties = properties_title(&mut package, main)?;
    finish(title.or(properties), markdown.trim())
}

// ---------------------------------------------------------------------------
// Paragraphs and tables, which Word and PowerPoint name alike
// ---------------------------------------------------------------------------

/// Elements that are not read, with all that is in them: text that a tracked
/// change took out, how a paragraph was before a change, the second copy of a
/// drawing for old programs, how to pronounce a word, and where tabs stop.
const SKIPPED: [&str; 9] = [
    "del",
    "moveFrom",
    "pPrChange",
    "rPrChange",
    "Fallback",
    "rt",
    "tabs",
    "tabLst",
    "numPrChange",
];

/// What a slide is made of. Each can be hidden, with all that is in it.
const SHAPES: [&str; 6] = ["sp", "grpSp", "graphicFrame", "pic", "cxnSp", "contentPart"];

/// Which text of a part is wanted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shapes {
    /// All of it: a Word document.
    All,
    /// All but the number, date and footer that every slide repeats.
    Slide,
    /// The notes only, not the picture of the slide or the page number.
    Notes,
}

#[derive(Default)]
struct Paragraph {
    text: String,
    style: Style,
    /// The open runs in it.
    runs: Vec<Run>,
    /// Whether it is in a drawing in a hidden run.
    in_hidden: bool,
    /// From the paragraph itself, before its style.
    level: Option<usize>,
    /// Whether it is in a list, if the paragraph itself says so.
    list: Option<bool>,
    indent: usize,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    /// The paragraphs of the open cell.
    cell: Option<Vec<String>>,
}

struct Block {
    text: String,
    is_list: bool,
}

/// A run: text of one look.
#[derive(Default)]
struct Run {
    /// Whether the run, or its own style, says that it is hidden.
    own: Option<bool>,
    by_style: bool,
    /// Whether it is inside a hidden run.
    in_hidden: bool,
}

/// Collects the text of one part.
struct TextReader<'a> {
    shapes: Shapes,
    styles: &'a Styles,
    /// How deep the reader is inside a skipped element.
    skipped: usize,
    in_text: bool,
    /// For each open choice between copies of one content, whether one was read.
    choices: Vec<bool>,
    is_hidden_slide: bool,
    /// For each open shape of a slide, whether it or a group around it is hidden.
    hidden_shapes: Vec<bool>,
    /// What the open shape of a slide is for, if it says so.
    placeholder: Option<String>,
    /// The open paragraphs. A text box puts one into another.
    paragraphs: Vec<Paragraph>,
    tables: Vec<Table>,
    blocks: Vec<Block>,
    title: Option<String>,
    /// The first heading.
    heading: Option<String>,
}

impl<'a> TextReader<'a> {
    fn new(shapes: Shapes, styles: &'a Styles) -> Self {
        Self {
            shapes,
            styles,
            skipped: 0,
            in_text: false,
            choices: Vec::new(),
            is_hidden_slide: false,
            hidden_shapes: Vec::new(),
            placeholder: None,
            paragraphs: Vec::new(),
            tables: Vec::new(),
            blocks: Vec::new(),
            title: None,
            heading: None,
        }
    }

    fn visit(&mut self, node: Node<'_>) {
        match node {
            Node::Start(name, element) => {
                if self.skipped > 0 || SKIPPED.contains(&name) || self.is_other(name, element) {
                    self.skipped += 1;
                } else {
                    self.start(name, element);
                }
            }
            Node::Text(text) => {
                if self.skipped == 0 && self.in_text {
                    self.push(text);
                }
            }
            Node::End(_) if self.skipped > 0 => self.skipped -= 1,
            Node::End(name) => self.end(name),
        }
    }

    /// Whether an element is the second copy of a content, or the number of the
    /// slide in a text.
    fn is_other(&mut self, name: &str, element: &BytesStart<'_>) -> bool {
        match name {
            "Choice" => {
                let read = self.choices.last_mut();
                read.is_some_and(|read| std::mem::replace(read, true))
            }
            "fld" => attr(element, "type").as_deref() == Some("slidenum"),
            _ => false,
        }
    }

    fn start(&mut self, name: &str, element: &BytesStart<'_>) {
        if SHAPES.contains(&name) {
            let in_hidden = self.hidden_shapes.last() == Some(&true);
            self.hidden_shapes.push(in_hidden);
        }
        match name {
            "t" => self.in_text = true,
            "sld" => {
                self.is_hidden_slide = attr(element, "show").is_some_and(|show| !is_on(&show));
            }
            "AlternateContent" => self.choices.push(false),
            "cNvPr" => {
                if let Some(is_hidden) = self.hidden_shapes.last_mut() {
                    *is_hidden |= attr(element, "hidden").is_some_and(|hidden| is_on(&hidden));
                }
            }
            "p" => {
                let in_hidden = self.is_hidden();
                self.paragraphs.push(Paragraph {
                    style: self.styles.default,
                    in_hidden,
                    ..Paragraph::default()
                });
            }
            "r" => {
                let in_hidden = self.run().is_some() && self.is_hidden();
                if let Some(paragraph) = self.paragraphs.last_mut() {
                    paragraph.runs.push(Run {
                        in_hidden,
                        ..Run::default()
                    });
                }
            }
            "rStyle" => {
                let style = attr(element, "val").map(|id| self.styles.get(&id));
                if let Some(run) = self.run() {
                    run.by_style = style.and_then(|style| style.is_hidden) == Some(true);
                }
            }
            "vanish" => {
                if let Some(run) = self.run() {
                    run.own = Some(is_set(element));
                }
            }
            "br" | "cr" => self.push("\n"),
            "tab" | "ptab" => self.push(" "),
            "noBreakHyphen" => self.push("-"),
            "sp" => self.placeholder = None,
            "ph" => {
                let kind = attr(element, "type");
                self.placeholder = Some(kind.unwrap_or_else(|| "obj".to_string()));
            }
            "tbl" => self.tables.push(Table::default()),
            "tr" => {
                if let Some(table) = self.tables.last_mut() {
                    table.rows.push(Vec::new());
                }
            }
            "tc" => {
                if let Some(table) = self.tables.last_mut() {
                    table.cell = Some(Vec::new());
                }
            }
            "pStyle" | "outlineLvl" | "ilvl" | "numId" => {
                let (Some(paragraph), Some(value)) =
                    (self.paragraphs.last_mut(), attr(element, "val"))
                else {
                    return;
                };
                match name {
                    "pStyle" => paragraph.style = self.styles.get(&value),
                    "outlineLvl" => paragraph.level = outline_level(&value),
                    // INTENTIONAL: what is no number is no indent.
                    "ilvl" => paragraph.indent = value.parse().unwrap_or(0).min(8),
                    _ => paragraph.list = Some(value != "0"),
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        if SHAPES.contains(&name) {
            self.hidden_shapes.pop();
        }
        match name {
            "t" => self.in_text = false,
            "AlternateContent" => {
                self.choices.pop();
            }
            "r" => {
                if let Some(paragraph) = self.paragraphs.last_mut() {
                    paragraph.runs.pop();
                }
            }
            "p" => {
                if let Some(paragraph) = self.paragraphs.pop() {
                    self.close_paragraph(&paragraph);
                }
            }
            "sp" => self.placeholder = None,
            "tc" => {
                if let Some(table) = self.tables.last_mut()
                    && let Some(cell) = table.cell.take()
                    && let Some(row) = table.rows.last_mut()
                {
                    row.push(cell.join(" "));
                }
            }
            "tbl" => {
                if let Some(table) = self.tables.pop() {
                    self.close_table(table);
                }
            }
            _ => {}
        }
    }

    /// The open run of the open paragraph.
    fn run(&mut self) -> Option<&mut Run> {
        self.paragraphs.last_mut()?.runs.last_mut()
    }

    /// Whether a reader of the document does not see the text that comes now.
    fn is_hidden(&self) -> bool {
        let Some(paragraph) = self.paragraphs.last() else {
            return false;
        };
        let no_run = Run::default();
        let run = paragraph.runs.last().unwrap_or(&no_run);
        // Word shows a text that the styles of both its paragraph and its run hide.
        let by_paragraph = paragraph.style.is_hidden == Some(true);
        let by_styles = self.styles.is_hidden || by_paragraph != run.by_style;
        paragraph.in_hidden || run.in_hidden || run.own.unwrap_or(by_styles)
    }

    fn push(&mut self, text: &str) {
        if self.is_hidden() {
            return;
        }
        if let Some(paragraph) = self.paragraphs.last_mut() {
            let kept = |c: &char| !c.is_control() || *c == '\n' || *c == '\t';
            paragraph.text.extend(text.chars().filter(kept));
        }
    }

    /// Whether the text of the open shape is wanted.
    fn is_wanted(&self) -> bool {
        if self.hidden_shapes.last() == Some(&true) {
            return false;
        }
        let kind = self.placeholder.as_deref();
        match self.shapes {
            Shapes::All => true,
            Shapes::Slide => !matches!(kind, Some("sldNum" | "dt" | "ftr" | "hdr")),
            Shapes::Notes => kind == Some("body"),
        }
    }

    fn close_paragraph(&mut self, paragraph: &Paragraph) {
        if paragraph.text.trim().is_empty() || !self.is_wanted() {
            return;
        }
        let line = one_line(&paragraph.text);
        if let Some(cell) = self.tables.last_mut().and_then(|table| table.cell.as_mut()) {
            cell.push(line);
            return;
        }
        let style = paragraph.style;
        let is_slide_title = self.shapes == Shapes::Slide
            && matches!(self.placeholder.as_deref(), Some("title" | "ctrTitle"));
        let is_title = is_slide_title || style.is_title;
        let level = match paragraph.level {
            // Under the `## Slide N` of its slide.
            _ if is_slide_title => Some(3),
            _ if is_title => Some(1),
            level => level.or(style.level),
        };
        let is_list = paragraph.list.unwrap_or(style.is_list);
        if is_title && self.title.is_none() {
            self.title = Some(line.clone());
        }
        let (text, is_list) = if let Some(level) = level {
            self.heading.get_or_insert_with(|| line.clone());
            (format!("{} {line}", "#".repeat(level.clamp(1, 6))), false)
        } else if is_list {
            (format!("{}- {line}", "  ".repeat(paragraph.indent)), true)
        } else {
            (plain(&paragraph.text), false)
        };
        self.blocks.push(Block { text, is_list });
    }

    /// Write a table, or put the text of one inside a cell into that cell.
    fn close_table(&mut self, mut table: Table) {
        table
            .rows
            .retain(|row| row.iter().any(|cell| !cell.is_empty()));
        if let Some(cell) = self.tables.last_mut().and_then(|table| table.cell.as_mut()) {
            cell.extend(table.rows.into_iter().flatten());
            return;
        }
        let mut text = String::new();
        for (index, row) in table.rows.iter().enumerate() {
            for cell in row {
                text.push_str("| ");
                text.push_str(&cell.replace('|', r"\|"));
                text.push(' ');
            }
            text.push_str("|\n");
            if index == 0 {
                text.push_str(&"|---".repeat(row.len()));
                text.push_str("|\n");
            }
        }
        if !text.is_empty() {
            text.truncate(text.trim_end().len());
            self.blocks.push(Block {
                text,
                is_list: false,
            });
        }
    }

    fn markdown(&self) -> String {
        let mut text = String::new();
        let mut after_list = false;
        for block in &self.blocks {
            if !text.is_empty() {
                let same_list = after_list && block.is_list;
                text.push_str(if same_list { "\n" } else { "\n\n" });
            }
            text.push_str(&block.text);
            after_list = block.is_list;
        }
        text
    }
}

/// `text` with every run of white space as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of an ordinary paragraph. One that would be a heading is not: a
/// slide could start another one with it.
fn plain(text: &str) -> String {
    let lines = text.trim().lines().map(|line| {
        let line = one_line(line);
        let rest = line.trim_start_matches('#');
        if rest.len() < line.len() && (rest.is_empty() || rest.starts_with(' ')) {
            format!("\\{line}")
        } else {
            line
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

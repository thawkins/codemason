//! Builds Word and PowerPoint files for tests. Depends on `zip`.
//!
//! Included with `#[path]` by the tests of other crates too.

#![allow(dead_code)]

use std::io::Write;

const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const SLIDES: &str = "application/vnd.openxmlformats-officedocument.presentationml";
const LINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A ZIP file with these parts, by name and content.
pub fn package<T: AsRef<[u8]>>(parts: &[(&str, T)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in parts {
        zip.start_file(*name, options).unwrap();
        zip.write_all(content.as_ref()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The parts, with others after them that are stored as they are.
pub fn package_with_stored(parts: &[(&str, String)], stored: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in parts {
        zip.start_file(*name, options).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    for (name, content) in stored {
        zip.start_file(name.as_str(), options).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// `[Content_Types].xml` for these parts and their types.
pub fn content_types(parts: &[(&str, &str)]) -> String {
    let parts = parts
        .iter()
        .map(|(part, kind)| format!("<Override PartName=\"/{part}\" ContentType=\"{kind}\"/>"));
    let parts: String = parts.collect();
    format!("<Types><Default Extension=\"xml\" ContentType=\"application/xml\"/>{parts}</Types>")
}

/// The parts of a Word document with `body` in `word/document.xml`. Its styles
/// are `Heading1` to `Heading3`, `Title`, `Bullets` (a list), `Own` (based on
/// `Heading2`) and `Ring` (based on itself).
pub fn docx_parts(body: &str) -> Vec<(&'static str, String)> {
    let mut styles: String = (1..=3)
        .map(|n| {
            format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"Heading{n}\"><w:name w:val=\"heading {n}\"/></w:style>"
            )
        })
        .collect();
    styles.push_str(
        "<w:style w:styleId=\"Title\"><w:name w:val=\"Title\"/></w:style>\
         <w:style w:styleId=\"Own\"><w:name w:val=\"Chapter\"/><w:basedOn w:val=\"Heading2\"/></w:style>\
         <w:style w:styleId=\"Ring\"><w:name w:val=\"Ring\"/><w:basedOn w:val=\"Ring\"/></w:style>\
         <w:style w:styleId=\"Bullets\"><w:name w:val=\"List Bullet\"/>\
         <w:pPr><w:numPr><w:numId w:val=\"1\"/></w:numPr></w:pPr></w:style>",
    );
    vec![
        (
            "[Content_Types].xml",
            content_types(&[
                ("word/document.xml", &format!("{WORD}.document.main+xml")),
                ("word/styles.xml", &format!("{WORD}.styles+xml")),
                (
                    "docProps/core.xml",
                    "application/vnd.openxmlformats-package.core-properties+xml",
                ),
            ]),
        ),
        (
            "word/document.xml",
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <w:document xmlns:w=\"w\"><w:body>{body}</w:body></w:document>"
            ),
        ),
        (
            "word/styles.xml",
            format!("<w:styles xmlns:w=\"w\">{styles}</w:styles>"),
        ),
    ]
}

/// A Word document with `body` in `word/document.xml`.
pub fn docx(body: &str) -> Vec<u8> {
    package(&docx_parts(body))
}

/// A paragraph of a Word document, with a style unless `style` is empty.
pub fn para(style: &str, text: &str) -> String {
    let style = if style.is_empty() {
        String::new()
    } else {
        format!("<w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>")
    };
    format!("<w:p>{style}<w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
}

/// A shape of a slide that is for `kind` (`title`, `body`, ...), or an ordinary
/// text box when that is empty, with one paragraph for each line of `text`.
pub fn shape(kind: &str, text: &str) -> String {
    let kind = if kind.is_empty() {
        String::new()
    } else {
        format!("<p:nvSpPr><p:nvPr><p:ph type=\"{kind}\"/></p:nvPr></p:nvSpPr>")
    };
    let lines = text.lines();
    let lines: String = lines
        .map(|line| format!("<a:p><a:r><a:t>{line}</a:t></a:r></a:p>"))
        .collect();
    format!("<p:sp>{kind}<p:txBody>{lines}</p:txBody></p:sp>")
}

/// A table of a slide.
pub fn slide_table(rows: &[&[&str]]) -> String {
    let rows = rows.iter().map(|row| {
        let cells = row.iter().map(|cell| {
            format!("<a:tc><a:txBody><a:p><a:r><a:t>{cell}</a:t></a:r></a:p></a:txBody></a:tc>")
        });
        format!("<a:tr>{}</a:tr>", cells.collect::<String>())
    });
    let rows: String = rows.collect();
    format!("<p:graphicFrame><a:graphic><a:tbl>{rows}</a:tbl></a:graphic></p:graphicFrame>")
}

/// The parts of a presentation. Each slide has its shapes and its notes, which
/// may be empty. The files are numbered from the last slide, so that their names
/// do not give the order.
pub fn pptx_parts(slides: &[(&str, &str)]) -> Vec<(String, String)> {
    let main = format!("{SLIDES}.presentation.main+xml");
    let mut parts = vec![(
        "[Content_Types].xml".to_string(),
        content_types(&[("ppt/presentation.xml", &main)]),
    )];
    let (mut order, mut links) = (String::new(), String::new());
    for (index, (shapes, notes)) in slides.iter().enumerate() {
        let file = slides.len() - index;
        order.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"rId{index}\"/>",
            256 + index
        ));
        links.push_str(&format!(
            "<Relationship Id=\"rId{index}\" Type=\"{LINK}/slide\" Target=\"slides/slide{file}.xml\"/>"
        ));
        parts.push((
            format!("ppt/slides/slide{file}.xml"),
            format!("<p:sld><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"),
        ));
        if !notes.is_empty() {
            parts.push((
                format!("ppt/slides/_rels/slide{file}.xml.rels"),
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{LINK}/notesSlide\" \
                     Target=\"../notesSlides/notes{file}.xml\"/></Relationships>"
                ),
            ));
            let shapes = shape("body", notes) + &shape("sldNum", "77");
            parts.push((
                format!("ppt/notesSlides/notes{file}.xml"),
                format!("<p:notes><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:notes>"),
            ));
        }
    }
    parts.push((
        "ppt/presentation.xml".to_string(),
        format!("<p:presentation><p:sldIdLst>{order}</p:sldIdLst></p:presentation>"),
    ));
    parts.push((
        "ppt/_rels/presentation.xml.rels".to_string(),
        format!("<Relationships>{links}</Relationships>"),
    ));
    parts
}

/// A presentation: see [`pptx_parts`].
pub fn pptx(slides: &[(&str, &str)]) -> Vec<u8> {
    let parts = pptx_parts(slides);
    let parts: Vec<(&str, &str)> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    package(&parts)
}

/// How an old Office file begins, with a stream of this name in it. A file with a
/// password has one named `EncryptedPackage`.
pub fn old_office(stream: &str) -> Vec<u8> {
    let mut bytes = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec();
    bytes.resize(1024, 0);
    bytes.extend(stream.encode_utf16().flat_map(u16::to_le_bytes));
    bytes.resize(2048, 0);
    bytes
}

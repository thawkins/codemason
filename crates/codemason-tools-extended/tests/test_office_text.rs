//! Tests for `office_text`: the text of Word and PowerPoint files that are built
//! here, and what files made to do harm come to.

#[path = "office_files.rs"]
mod office_files;

use codemason_tools_extended::office_text::{
    MAX_PART_BYTES, MAX_PARTS, MAX_TEXT_BYTES, MAX_XML_DEPTH, OfficeError, OfficeKind, docx_text,
    office_text, pptx_text,
};
use office_files::*;

fn word(body: &str) -> String {
    docx_text(&docx(body)).unwrap().markdown
}

#[test]
fn test_docx_headings_lists_and_tables() {
    let item = |level: u32, text: &str| {
        format!(
            "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"4\"/></w:numPr>\
             </w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"
        )
    };
    let cell = |text: &str| format!("<w:tc><w:tcPr/>{}</w:tc>", para("", text));
    let row = |cells: &[&str]| {
        let cells: String = cells.iter().map(|text| cell(text)).collect();
        format!("<w:tr>{cells}</w:tr>")
    };
    let body = [
        para("Title", "Prices of 2026"),
        para("Heading1", "Summary"),
        para("", "Prices went up."),
        para("Own", "Details"),
        para("Ring", "A style based on itself."),
        "<w:p><w:pPr><w:outlineLvl w:val=\"3\"/></w:pPr><w:r><w:t>Deep</w:t></w:r></w:p>".into(),
        item(0, "one"),
        item(1, "one a"),
        para("Bullets", "two"),
        format!(
            "<w:tbl>{}{}{}</w:tbl>",
            row(&["Plan", "Price"]),
            row(&["Pro | Team", "20 USD"]),
            row(&["", ""])
        ),
        para("", "End."),
    ];
    let text = docx_text(&docx(&body.concat())).unwrap();
    assert_eq!(text.title.as_deref(), Some("Prices of 2026"));
    assert_eq!(
        text.markdown,
        "# Prices of 2026\n\n# Summary\n\nPrices went up.\n\n## Details\n\n\
         A style based on itself.\n\n#### Deep\n\n- one\n  - one a\n- two\n\n\
         | Plan | Price |\n|---|---|\n| Pro \\| Team | 20 USD |\n\nEnd."
    );
}

#[test]
fn test_docx_split_runs_join_into_words() {
    let body = "<w:p><w:pPr><w:tabs><w:tab w:val=\"left\"/></w:tabs></w:pPr>\
        <w:r><w:t>Hel</w:t></w:r><w:proofErr/><w:r><w:rPr><w:b/></w:rPr><w:t>lo</w:t></w:r>\
        <w:r><w:t xml:space=\"preserve\"> to </w:t></w:r><w:hyperlink r:id=\"rId9\"><w:r>\
        <w:t>R&amp;D &#8212; all</w:t></w:r></w:hyperlink><w:r><w:tab/><w:t>of</w:t><w:br/>\
        <w:t>you</w:t></w:r></w:p>";
    assert_eq!(word(body), "Hello to R&D \u{2014} all of\nyou");
}

#[test]
fn test_deleted_tracked_text_is_left_out() {
    let body = "<w:p><w:pPr><w:pPrChange><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr>\
        </w:pPrChange></w:pPr><w:r><w:rPr><w:del/></w:rPr><w:t xml:space=\"preserve\">The price is </w:t></w:r>\
        <w:del><w:r><w:delText>10</w:delText></w:r><w:r><w:t>11</w:t></w:r></w:del>\
        <w:ins><w:r><w:t>20</w:t></w:r></w:ins>\
        <w:moveFrom><w:r><w:t>old place</w:t></w:r></w:moveFrom>\
        <w:r><w:instrText>PAGE</w:instrText><w:t xml:space=\"preserve\"> USD</w:t></w:r></w:p>";
    assert_eq!(word(body), "The price is 20 USD");
}

/// A text box is in the file twice, for new and for old programs.
#[test]
fn test_a_text_box_is_read_once() {
    let boxed = format!("<w:txbxContent>{}</w:txbxContent>", para("", "In a box."));
    let body = format!(
        "<w:p><w:r><mc:AlternateContent><mc:Choice>{boxed}</mc:Choice><mc:Fallback>{boxed}\
         </mc:Fallback></mc:AlternateContent></w:r><w:r><w:t>Around it.</w:t></w:r></w:p>"
    );
    assert_eq!(word(&body), "In a box.\n\nAround it.");
}

/// A table in a cell has no form in Markdown, but its text is kept.
#[test]
fn test_a_table_in_a_cell_keeps_its_text() {
    let inner = format!(
        "<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>",
        para("", "in")
    );
    let body = format!(
        "<w:tbl><w:tr><w:tc>{}{inner}</w:tc></w:tr></w:tbl>",
        para("", "out")
    );
    assert_eq!(word(&body), "| out in |\n|---|");
}

#[test]
fn test_pptx_slides_are_in_show_order_with_notes() {
    let first = shape("ctrTitle", "Roadmap") + &shape("ftr", "Confidential");
    let table = slide_table(&[&["Quarter", "Sales"], &["Q1", "42"]]);
    let second = shape("title", "Sales") + &shape("body", "Up\nagain") + &table;
    let picture = "<p:pic/>";
    let last = shape("", "## Slide 9") + &shape("sldNum", "4");
    let slides = [
        (first.as_str(), ""),
        (&second, "Say it slowly."),
        (picture, ""),
        (&last, ""),
    ];
    let text = pptx_text(&pptx(&slides)).unwrap();
    assert_eq!(text.title.as_deref(), Some("Roadmap"));
    assert_eq!(
        text.markdown,
        "## Slide 1\n\n### Roadmap\n\n\
         ## Slide 2\n\n### Sales\n\nUp\n\nagain\n\n| Quarter | Sales |\n|---|---|\n| Q1 | 42 |\n\n\
         ### Speaker notes\n\nSay it slowly.\n\n\
         ## Slide 4\n\n\\## Slide 9"
    );
}

/// A title the program made up is none.
#[test]
fn test_the_title_comes_from_the_page_then_the_properties_then_a_heading() {
    let title = |body: &str, properties: &str| {
        let mut parts = docx_parts(body);
        parts.push((
            "docProps/core.xml",
            format!("<cp:coreProperties><dc:title>{properties}</dc:title></cp:coreProperties>"),
        ));
        docx_text(&package(&parts)).unwrap().title
    };
    let heading = para("Heading1", "A heading");
    let titled = heading.clone() + &para("Title", "On the page");
    assert_eq!(title(&titled, "Kept").as_deref(), Some("On the page"));
    assert_eq!(title(&heading, "Q&amp;A").as_deref(), Some("Q&A"));
    let made_up = title(&heading, "Microsoft Word - draft3.docx");
    assert_eq!(made_up.as_deref(), Some("A heading"));
    assert_eq!(title(&para("", "Text."), " "), None);
}

/// The names of the parts are those the file gives, and its text may be UTF-16.
#[test]
fn test_the_main_part_is_the_one_the_package_names() {
    let kind = "application/vnd.ms-word.document.macroEnabled.main+xml";
    let types = content_types(&[("word/document2.xml", kind)]);
    let xml = format!("<w:document>{}</w:document>", para("", "Gr\u{fc}n"));
    let mut document = vec![0xFF, 0xFE];
    document.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    let file = package(&[
        ("[Content_Types].xml", types.into_bytes()),
        ("word/document2.xml", document),
        ("word/vbaProject.bin", b"macro".to_vec()),
    ]);
    let (kind, text) = office_text(&file).unwrap();
    assert_eq!(
        (kind, text.markdown.as_str()),
        (OfficeKind::Word, "Gr\u{fc}n")
    );
}

// ---------------------------------------------------------------------------
// Files made to do harm
// ---------------------------------------------------------------------------

/// Set the unpacked size that the file claims for each part to 10 bytes.
fn claim_small_parts(file: &mut [u8]) {
    for (start, size_at) in [(b"PK\x03\x04", 22), (b"PK\x01\x02", 24)] {
        let at: Vec<usize> = file
            .windows(4)
            .enumerate()
            .filter(|(_, bytes)| bytes == start)
            .map(|(at, _)| at)
            .collect();
        for at in at {
            file[at + size_at..at + size_at + 4].copy_from_slice(&10_u32.to_le_bytes());
        }
    }
}

#[test]
fn test_unpacked_size_is_counted_not_trusted() {
    let filler = " ".repeat(MAX_PART_BYTES);
    let mut file = docx(&(filler + &para("", "Text.")));
    assert!(file.len() < 1024 * 1024, "packed small: {}", file.len());
    assert_eq!(docx_text(&file), Err(OfficeError::TooLarge));
    claim_small_parts(&mut file);
    let error = docx_text(&file).unwrap_err();
    assert!(
        matches!(error, OfficeError::TooLarge | OfficeError::Damaged),
        "{error:?}"
    );

    // Each slide is within the limit of a part, all of them are not.
    let filler = " ".repeat(MAX_PART_BYTES - 1024 * 1024);
    let slide = filler + &shape("", "Text.");
    let slides = [(slide.as_str(), ""), (&slide, ""), (&slide, "")];
    assert!(pptx_text(&pptx(&slides[..2])).is_ok());
    assert_eq!(pptx_text(&pptx(&slides)), Err(OfficeError::TooLarge));
}

#[test]
fn test_too_many_parts_are_refused() {
    let with = |parts: usize| {
        let names: Vec<String> = (0..parts).map(|n| format!("media/{n}")).collect();
        let document = docx_parts(&para("", "Text."));
        let document = document.iter().map(|(name, text)| (*name, text.as_str()));
        let parts: Vec<_> = document
            .chain(names.iter().map(|n| (n.as_str(), "")))
            .collect();
        docx_text(&package(&parts))
    };
    assert_eq!(with(MAX_PARTS), Err(OfficeError::TooLarge));
    assert!(with(MAX_PARTS - 3).is_ok());
    // Ends of directories that the reader would try one by one.
    let mut file = docx(&para("", "Text."));
    file.extend(b"PK\x05\x06".repeat(200));
    assert_eq!(docx_text(&file), Err(OfficeError::TooLarge));
}

#[test]
fn test_entities_and_outside_links_are_not_followed() {
    for declaration in [
        "<!DOCTYPE d [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]>",
        "<!DOCTYPE d SYSTEM \"http://127.0.0.1/x.dtd\">",
    ] {
        let mut parts = docx_parts("");
        parts[1].1 = format!("{declaration}<w:document>{}</w:document>", para("", "&b;"));
        assert_eq!(docx_text(&package(&parts)), Err(OfficeError::Doctype));
        // In a part that is read for the styles only, too.
        let mut parts = docx_parts(&para("", "Text."));
        parts[2].1.insert_str(0, declaration);
        assert_eq!(docx_text(&package(&parts)), Err(OfficeError::Doctype));
    }
    assert_eq!(word(&para("", "a&unknown;b &lt;c&gt;")), "ab <c>");

    // A slide that is said to be elsewhere, and one outside the package.
    let mut parts = pptx_parts(&[(&shape("", "Text."), "")]);
    let links = parts.last_mut().unwrap();
    links.1 = links.1.replace("Id=", "TargetMode=\"External\" Id=");
    let parts: Vec<_> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    assert_eq!(pptx_text(&package(&parts)), Err(OfficeError::Damaged));
    let mut parts = pptx_parts(&[(&shape("", "Text."), "")]);
    let links = parts.last_mut().unwrap();
    links.1 = links
        .1
        .replace("slides/slide1.xml", "../../../../etc/passwd");
    let parts: Vec<_> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    assert_eq!(pptx_text(&package(&parts)), Err(OfficeError::Damaged));
}

#[test]
fn test_deep_nesting_and_long_text_have_limits() {
    let nested = |levels: usize| {
        let (open, close) = ("<w:sdt>".repeat(levels), "</w:sdt>".repeat(levels));
        docx_text(&docx(&format!("{open}{}{close}", para("", "Text."))))
    };
    assert_eq!(nested(MAX_XML_DEPTH), Err(OfficeError::TooDeep));
    assert!(nested(MAX_XML_DEPTH - 5).is_ok());

    let text = word(&para("", &"\u{e9}t\u{e9} ".repeat(MAX_TEXT_BYTES / 4)));
    assert!(text.ends_with("[Content truncated]"));
    assert!(text.len() < MAX_TEXT_BYTES + 100);
}

/// A show that repeats a slide has it once.
#[test]
fn test_a_repeated_slide_is_read_once() {
    let mut parts = pptx_parts(&[(&shape("", "Text."), "")]);
    let show = parts
        .iter_mut()
        .find(|(name, _)| name == "ppt/presentation.xml");
    let show = &mut show.unwrap().1;
    *show = show.replace(
        "<p:sldId id=\"256\" r:id=\"rId0\"/>",
        &"<p:sldId id=\"256\" r:id=\"rId0\"/>".repeat(1000),
    );
    let parts: Vec<_> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let text = pptx_text(&package(&parts)).unwrap();
    assert_eq!(text.markdown, "## Slide 1\n\nText.");
}

#[test]
fn test_broken_password_and_old_files_are_skipped_with_a_reason() {
    let file = docx(&para("", "Text."));
    let xml = |document: &str| {
        let mut parts = docx_parts("");
        parts[1].1 = document.to_string();
        package(&parts)
    };
    // Set the flag that says a part is encrypted.
    let mut locked = file.clone();
    for (start, flags_at) in [(b"PK\x03\x04", 6), (b"PK\x01\x02", 8)] {
        for at in 0..locked.len() - 4 {
            if &locked[at..at + 4] == start {
                locked[at + flags_at] |= 1;
            }
        }
    }
    let other = package(&[("a.txt", "Text.")]);
    let sheet = package(&[(
        "[Content_Types].xml",
        content_types(&[(
            "xl/workbook.xml",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        )]),
    )]);
    // The type is there, the part is not.
    let hollow = package(&docx_parts("")[..1]);
    let cases = [
        (old_office("WordDocument"), OfficeError::OldFormat),
        (old_office("EncryptedPackage"), OfficeError::Password),
        (locked, OfficeError::Password),
        (file[..file.len() / 2].to_vec(), OfficeError::Damaged),
        (xml("<w:document><w:p>"), OfficeError::Damaged),
        (xml("<w:document></w:body>"), OfficeError::Damaged),
        (docx("<w:p/>"), OfficeError::NoText),
        (other, OfficeError::NotADocument),
        (sheet, OfficeError::NotADocument),
        (hollow, OfficeError::NotADocument),
        (b"<html>".to_vec(), OfficeError::NotADocument),
        (Vec::new(), OfficeError::NotADocument),
    ];
    for (index, (file, reason)) in cases.iter().enumerate() {
        assert_eq!(office_text(file).unwrap_err(), *reason, "case {index}");
    }
    // Each of the two readers takes its own kind only.
    assert_eq!(pptx_text(&file), Err(OfficeError::NotADocument));
    let show = pptx(&[(&shape("", "Text."), "")]);
    assert_eq!(docx_text(&show), Err(OfficeError::NotADocument));
    assert_eq!(OfficeError::Password.to_string(), "the file has a password");
}

/// Whatever the bytes are, there is an answer and no panic.
#[test]
fn test_damaged_copies_of_valid_files_do_no_harm() {
    let table = slide_table(&[&["a", "b"], &["c", "d"]]);
    let files = [
        docx(&(para("Heading1", "Title") + &para("", "Some text &amp; more."))),
        pptx(&[(&shape("title", "One"), "Notes."), (&table, "")]),
    ];
    for file in &files {
        assert!(office_text(file).is_ok());
        for end in 0..file.len() {
            assert!(office_text(&file[..end]).is_err(), "cut at {end}");
        }
        for at in 0..file.len() {
            for bit in [0x01, 0x10, 0x80] {
                let mut flipped = file.clone();
                flipped[at] ^= bit;
                // INTENTIONAL: any answer will do.
                let _ = office_text(&flipped);
            }
        }
    }
    // The same for the XML itself, past the checksums of the package.
    let parts = docx_parts(&para("Own", "Some text &amp; more."));
    let document = parts[1].1.clone();
    for at in 0..document.len() {
        let mut parts = parts.clone();
        parts[1].1.truncate(at);
        assert!(docx_text(&package(&parts)).is_err(), "cut at {at}");
        let mut flipped = document.clone().into_bytes();
        flipped[at] ^= 0x08;
        let parts: Vec<_> = [
            (parts[0].0, parts[0].1.clone().into_bytes()),
            (parts[1].0, flipped),
            (parts[2].0, parts[2].1.clone().into_bytes()),
        ]
        .into();
        // INTENTIONAL: any answer will do.
        let _ = docx_text(&package(&parts));
    }
}

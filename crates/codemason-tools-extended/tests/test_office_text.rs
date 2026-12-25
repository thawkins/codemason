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

/// Of the choices for different programs, only the first is the text.
#[test]
fn test_one_choice_of_a_drawing_is_read() {
    let choice = |text: &str| format!("<mc:Choice>{}</mc:Choice>", para("", text));
    let inner = format!(
        "<mc:AlternateContent>{}{}</mc:AlternateContent>",
        choice("inner"),
        choice("inner again")
    );
    let body = format!(
        "<mc:AlternateContent>{}{inner}<mc:Choice>{inner}</mc:Choice></mc:AlternateContent>{}\
         <mc:AlternateContent>{}</mc:AlternateContent>",
        choice("one"),
        para("", "between"),
        choice("two")
    );
    assert_eq!(word(&body), "one\n\ninner\n\nbetween\n\ntwo");
}

#[test]
fn test_hidden_text_is_left_out() {
    let run = |look: &str, text: &str| {
        format!("<w:r><w:rPr>{look}</w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
    };
    let body = [
        "<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr>".to_string(),
        run("", "Seen"),
        run("<w:vanish/>", " HIDDEN"),
        run("<w:vanish w:val=\"true\"/>", " HIDDEN"),
        run("<w:vanish w:val=\"0\"/>", " too"),
        run(
            "<w:rPrChange><w:rPr><w:vanish/></w:rPr></w:rPrChange>",
            " now",
        ),
        run("<w:rStyle w:val=\"Secret\"/>", " HIDDEN"),
        run(
            "<w:rStyle w:val=\"Secret\"/><w:vanish w:val=\"false\"/>",
            " shown",
        ),
        // A text box in a hidden run, with a run of its own that says otherwise.
        "<w:r><w:rPr><w:vanish/></w:rPr><w:drawing><w:txbxContent>".to_string(),
        "<w:p>".to_string() + &run("<w:vanish w:val=\"0\"/>", "HIDDEN") + "</w:p>",
        "</w:txbxContent></w:drawing><w:t>HIDDEN</w:t></w:r>".to_string(),
        "</w:p>".to_string(),
        para("Whisper", "HIDDEN"),
        format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Whisper\"/></w:pPr>{}</w:p>",
            run("<w:vanish w:val=\"0\"/>", "Loud")
        ),
    ];
    let styles = "<w:style w:styleId=\"Secret\"><w:rPr><w:vanish/></w:rPr></w:style>\
        <w:style w:styleId=\"Whisper\"><w:basedOn w:val=\"Secret\"/></w:style>";
    let with_styles = |body: &str, styles: &str| {
        let mut parts = docx_parts(body);
        parts[2].1 = format!("<w:styles>{styles}</w:styles>");
        docx_text(&package(&parts))
    };
    let text = with_styles(&body.concat(), styles).unwrap().markdown;
    assert_eq!(text, "Seen too now shown\n\nLoud");
    // The style of all paragraphs that name none, and the look of all text.
    for styles in [
        "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:rPr><w:vanish/>\
         </w:rPr></w:style>",
        "<w:docDefaults><w:rPrDefault><w:rPr><w:vanish/></w:rPr></w:rPrDefault></w:docDefaults>",
    ] {
        let text = with_styles(&para("", "HIDDEN"), styles);
        assert_eq!(text, Err(OfficeError::NoText), "{styles}");
    }
}

#[test]
fn test_hidden_slides_and_shapes_are_left_out() {
    let hidden = |kind: &str, content: &str| {
        format!("<p:{kind}><p:nvPr><p:cNvPr id=\"2\" hidden=\"1\"/></p:nvPr>{content}</p:{kind}>")
    };
    let line = "<a:p><a:r><a:t>HIDDEN</a:t></a:r></a:p>";
    let last = [
        hidden("sp", line),
        hidden("grpSp", &shape("", "HIDDEN")),
        hidden("pic", ""),
        shape("", "Last."),
    ]
    .concat();
    let slides = [
        (shape("title", "First"), ""),
        (shape("title", "HIDDEN"), "HIDDEN"),
        (last, ""),
    ];
    let slides = slides
        .each_ref()
        .map(|(shapes, notes)| (shapes.as_str(), *notes));
    let mut parts = pptx_parts(&slides);
    for (name, content) in &mut parts {
        // The files are numbered from the last slide.
        if name == "ppt/slides/slide2.xml" {
            *content = content.replace("<p:sld>", "<p:sld show=\"0\">");
        } else if name.starts_with("ppt/slides/slide") {
            *content = content.replace("<p:sld>", "<p:sld show=\"1\">");
        }
    }
    let parts: Vec<_> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let text = pptx_text(&package(&parts)).unwrap();
    assert_eq!(
        text.markdown,
        "## Slide 1\n\n### First\n\n## Slide 3\n\nLast."
    );
}

#[test]
fn test_the_number_of_a_slide_is_not_its_text() {
    let field = |kind: &str, text: &str| {
        format!("<a:fld id=\"{{1}}\" type=\"{kind}\"><a:t>{text}</a:t></a:fld>")
    };
    let text = format!(
        "<p:sp><a:p><a:r><a:t>Hi</a:t></a:r>{}{}</a:p></p:sp>",
        field("slidenum", "7"),
        field("datetime1", " 2026")
    );
    let text = pptx_text(&pptx(&[(&text, "")])).unwrap();
    assert_eq!(text.markdown, "## Slide 1\n\nHi 2026");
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

/// What `work` comes to. It takes seconds at most when its limits hold, and many
/// minutes when they do not.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = std::sync::mpsc::channel();
    // INTENTIONAL: nobody waits any more when the time is over.
    std::thread::spawn(move || drop(send.send(work())));
    let result = receive.recv_timeout(std::time::Duration::from_secs(100));
    result.expect("the work is not bounded")
}

/// Paragraphs that use a style with long names behind it are read once each.
#[test]
fn test_long_style_names_do_not_repeat_for_each_paragraph() {
    let long = |n: usize| format!("{n}{}", "x".repeat(1_000_000));
    let mut styles = format!(
        "<w:style w:styleId=\"s\"><w:basedOn w:val=\"{}\"/></w:style>",
        long(0)
    );
    for n in 0..8 {
        styles.push_str(&format!(
            "<w:style w:styleId=\"{}\"><w:basedOn w:val=\"{}\"/></w:style>",
            long(n),
            long(n + 1)
        ));
    }
    let mut parts = docx_parts(&para("s", "a").repeat(100_000));
    parts[2].1 = format!("<w:styles>{styles}</w:styles>");
    let file = package(&parts);
    let text = in_time(move || docx_text(&file)).unwrap();
    assert_eq!(text.markdown.len(), 3 * 100_000 - 2);
}

/// A show can name one slide with a long name many times.
#[test]
fn test_a_long_part_name_does_not_repeat_for_each_slide() {
    let name = format!("ppt/{}.xml", "x".repeat(60_000));
    let mut parts = pptx_parts(&[(&shape("", "Text."), "")]);
    for (part, content) in &mut parts {
        if part == "ppt/slides/slide1.xml" {
            part.clone_from(&name);
        }
        *content = content.replace("slides/slide1.xml", &name["ppt/".len()..]);
        let id = "<p:sldId id=\"256\" r:id=\"rId0\"/>";
        *content = content.replace(id, &id.repeat(600_000));
    }
    let parts: Vec<_> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let file = package(&parts);
    let text = in_time(move || pptx_text(&file)).unwrap();
    assert_eq!(text.markdown, "## Slide 1\n\nText.");
}

/// Links that take many ways to one slide, from a folder with a long name.
#[test]
fn test_links_from_a_long_folder_lead_to_the_slide_once() {
    let folder = format!("{}ppt", "a/".repeat(30_000));
    let ways = [
        "slides/slide1.xml",
        "./slides//slide1.xml",
        "../ppt/slides/slide1.xml",
        "x/../../../a/ppt/slides/slide1.xml",
    ];
    let mut parts = pptx_parts(&[(&shape("", "Text."), "")]);
    for (part, content) in &mut parts {
        *part = part.replacen("ppt/", &format!("{folder}/"), 1);
        *content = content.replace("/ppt/", &format!("/{folder}/"));
        let (id, link) = ("r:id=\"rId0\"", "slides/slide1.xml");
        if let Some((start, rest)) = content.split_once("<p:sldId ") {
            let (_, end) = rest.split_once("/>").unwrap();
            let ids = (0..9_999).map(|n| format!("<p:sldId {}/>", id.replace('0', &n.to_string())));
            *content = format!("{start}{}{end}", ids.collect::<String>());
        } else if let Some(at) = content.find("<Relationship Id=\"rId0\"") {
            let (start, link_and_end) = content.split_at(at);
            let (one, end) = link_and_end.split_once("/>").unwrap();
            let all = (0..9_999).map(|n| {
                let one = one.replace("rId0", &format!("rId{n}"));
                one.replace(link, ways[n % ways.len()]) + "/>"
            });
            *content = format!("{start}{}{end}", all.collect::<String>());
        }
    }
    let parts: Vec<_> = parts
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let file = package(&parts);
    let text = in_time(move || pptx_text(&file)).unwrap();
    assert_eq!(text.markdown, "## Slide 1\n\nText.");
}

/// A file with the `parts`, and with parts of these names that are all the same
/// bytes of the file: `stream`, which unpacks to nothing.
fn overlapping(parts: &[(&str, &str)], names: &[String], stream: &[u8]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut directory = Vec::new();
    let mut entries = 0_u16;
    let mut entry = |name: &str, method: u16, crc: u32, sizes: [usize; 2], at: usize| {
        directory.extend(b"PK\x01\x02\x14\0\x14\0\0\0");
        directory.extend(method.to_le_bytes());
        directory.extend([0; 4]);
        directory.extend(crc.to_le_bytes());
        directory.extend(sizes.map(|size| (size as u32).to_le_bytes()).concat());
        directory.extend((name.len() as u16).to_le_bytes());
        directory.extend([0; 12]);
        directory.extend((at as u32).to_le_bytes());
        directory.extend(name.as_bytes());
        entries += 1;
    };
    let local = |file: &mut Vec<u8>, method: u16, crc: u32, sizes: [usize; 2], bytes: &[u8]| {
        let at = file.len();
        file.extend(b"PK\x03\x04\x14\0\0\0");
        file.extend(method.to_le_bytes());
        file.extend([0; 4]);
        file.extend(crc.to_le_bytes());
        file.extend(sizes.map(|size| (size as u32).to_le_bytes()).concat());
        file.extend([1, 0, 0, 0, b'x']);
        file.extend(bytes);
        at
    };
    for (name, content) in parts {
        let crc = crc_of(content.as_bytes());
        let sizes = [content.len(); 2];
        let at = local(&mut file, 0, crc, sizes, content.as_bytes());
        entry(name, 0, crc, sizes, at);
    }
    let sizes = [stream.len(), 0];
    let at = local(&mut file, 8, 0, sizes, stream);
    for name in names {
        entry(name, 8, 0, sizes, at);
    }
    let start = file.len() as u32;
    file.extend(&directory);
    file.extend(b"PK\x05\x06\0\0\0\0");
    file.extend([entries.to_le_bytes(); 2].concat());
    file.extend((directory.len() as u32).to_le_bytes());
    file.extend(start.to_le_bytes());
    file.extend([0; 2]);
    file
}

fn crc_of(bytes: &[u8]) -> u32 {
    bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 * (crc & 1))
        })
    }) ^ !0
}

/// Slides that share the bytes they are read from: they unpack to nothing, but
/// are read through each time.
#[test]
fn test_parts_that_overlap_are_refused() {
    let empty_blocks = |count: usize| {
        let mut stream = [0, 0, 0, 0xFF, 0xFF].repeat(count);
        stream.extend([1, 0, 0, 0xFF, 0xFF]);
        stream
    };
    let text = shape("", "Text.");
    let read = |hollow: usize, stream: &[u8]| {
        let mut slides = vec![("", ""); hollow];
        slides.push((&text, ""));
        let mut parts = pptx_parts(&slides);
        // The last slide is in the first file.
        let is_hollow =
            |name: &str| name.starts_with("ppt/slides/") && name != "ppt/slides/slide1.xml";
        let names = parts.iter().map(|part| part.0.clone());
        let names: Vec<String> = names.filter(|name| is_hollow(name)).collect();
        parts.retain(|(name, _)| !is_hollow(name));
        let parts: Vec<_> = parts
            .iter()
            .map(|(n, c)| (n.as_str(), c.as_str()))
            .collect();
        pptx_text(&overlapping(&parts, &names, stream))
    };
    let alone = read(1, &empty_blocks(20_000)).unwrap();
    assert_eq!(alone.markdown, "## Slide 2\n\nText.");
    assert_eq!(read(20, &empty_blocks(20_000)), Err(OfficeError::TooLarge));
}

/// Workbooks behind the charts of a deck are ZIP files in the ZIP file.
#[test]
fn test_a_document_with_many_embedded_files_is_read() {
    let sheets: Vec<(String, String)> = (0..20)
        .map(|n| (format!("xl/worksheets/sheet{n}.xml"), String::new()))
        .collect();
    let sheets: Vec<_> = sheets
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let workbook = package(&sheets);
    let stored: Vec<(String, Vec<u8>)> = (0..600)
        .map(|n| (format!("word/embeddings/book{n}.xlsx"), workbook.clone()))
        .collect();
    let file = package_with_stored(&docx_parts(&para("", "Text.")), &stored);
    assert_eq!(docx_text(&file).unwrap().markdown, "Text.");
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

//! Usage preferences of a `Content-Usage` line, as the IETF AIPREF drafts write
//! them: a Structured Fields dictionary (RFC 9651), such as
//! `train-ai=y, ai-use=n`.
//!
//! The dictionary is parsed strictly. When it is not a valid one, nothing is
//! known of the site's preferences.
//!
//! No dependencies.

/// Whether `preferences` say `ai-use=n`. `None` when they are not a valid
/// dictionary.
///
/// Keys are in lower case, the last value of a key counts, and parameters have
/// no meaning.
pub(super) fn refuses_ai_use(preferences: &str) -> Option<bool> {
    let mut input = Input(preferences.trim_matches(' ').as_bytes());
    let mut refused = false;
    while !input.0.is_empty() {
        let key = input.key()?;
        let value = if input.eat(b'=') {
            input.member_value()?
        } else {
            &[]
        };
        input.parameters()?;
        if key == b"ai-use" {
            refused = value == b"n";
        }
        input.skip(|b| matches!(b, b' ' | b'\t'));
        if input.0.is_empty() {
            break;
        }
        if !input.eat(b',') {
            return None;
        }
        input.skip(|b| matches!(b, b' ' | b'\t'));
        // A comma at the end is an error.
        input.0.first()?;
    }
    Some(refused)
}

/// What is left to parse. A method that gives `None` met an error.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn eat(&mut self, byte: u8) -> bool {
        match self.0.split_first() {
            Some((first, rest)) if *first == byte => {
                self.0 = rest;
                true
            }
            Some(_) | None => false,
        }
    }

    /// Take the bytes at the start that are `wanted`.
    fn skip(&mut self, wanted: impl Fn(u8) -> bool) -> &'a [u8] {
        let end = self.0.iter().position(|b| !wanted(*b));
        let (taken, rest) = self.0.split_at(end.unwrap_or(self.0.len()));
        self.0 = rest;
        taken
    }

    fn key(&mut self) -> Option<&'a [u8]> {
        let first = self.0.first()?;
        (first.is_ascii_lowercase() || *first == b'*').then(|| {
            self.skip(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'_' | b'-' | b'.' | b'*')
            })
        })
    }

    /// `;key=value` as often as there is one.
    fn parameters(&mut self) -> Option<()> {
        while self.eat(b';') {
            self.skip(|b| b == b' ');
            self.key()?;
            if self.eat(b'=') {
                self.bare_item()?;
            }
        }
        Some(())
    }

    /// An item, or a list of items in brackets.
    fn member_value(&mut self) -> Option<&'a [u8]> {
        let whole = self.0;
        if !self.eat(b'(') {
            return self.bare_item();
        }
        loop {
            let spaces = self.skip(|b| b == b' ').len();
            if self.eat(b')') {
                return Some(taken(whole, self.0));
            }
            let first = whole.len() == self.0.len() + 1 + spaces;
            if !first && spaces == 0 {
                return None;
            }
            self.bare_item()?;
            self.parameters()?;
        }
    }

    /// The text of one item.
    fn bare_item(&mut self) -> Option<&'a [u8]> {
        let whole = self.0;
        match *whole.first()? {
            b'"' => self.string()?,
            b'%' => {
                self.eat(b'%');
                self.string()?;
            }
            b':' => {
                self.eat(b':');
                self.skip(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
                self.eat(b':').then_some(())?;
            }
            b'?' => {
                self.eat(b'?');
                (self.eat(b'0') || self.eat(b'1')).then_some(())?;
            }
            b'@' => {
                self.eat(b'@');
                self.number()?;
            }
            b'-' | b'0'..=b'9' => self.number()?,
            first if first.is_ascii_alphabetic() || first == b'*' => {
                self.skip(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~:/".contains(&b));
            }
            _ => return None,
        }
        Some(taken(whole, self.0))
    }

    fn string(&mut self) -> Option<()> {
        self.eat(b'"').then_some(())?;
        loop {
            self.skip(|b| matches!(b, b' '..=b'~') && b != b'"' && b != b'\\');
            if self.eat(b'"') {
                return Some(());
            }
            // Only a quote and a backslash can be escaped.
            (self.eat(b'\\') && (self.eat(b'"') || self.eat(b'\\'))).then_some(())?;
        }
    }

    fn number(&mut self) -> Option<()> {
        self.eat(b'-');
        let whole = self.skip(|b| b.is_ascii_digit()).len();
        let fraction = self
            .eat(b'.')
            .then(|| self.skip(|b| b.is_ascii_digit()).len());
        let valid = match fraction {
            Some(digits) => (1..=12).contains(&whole) && (1..=3).contains(&digits),
            None => (1..=15).contains(&whole),
        };
        valid.then_some(())
    }
}

/// What was taken from `whole` when `rest` is left of it.
fn taken<'a>(whole: &'a [u8], rest: &[u8]) -> &'a [u8] {
    &whole[..whole.len() - rest.len()]
}

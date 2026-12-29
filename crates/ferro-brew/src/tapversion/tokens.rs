//! The words of a file in Ruby, as far as it takes to tell what is in what: the texts, the
//! comments and the documents inside are passed over whole, so that a word in them is not
//! taken for one of the file. It goes forward only: its time is that of the length.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum What<'a> {
    /// A name or a keyword.
    Word(&'a str),
    /// `"text"` where nothing is computed nor escaped.
    Text(&'a str),
    /// A text that is, a list, a pattern.
    Other,
    Symbol(&'a str),
    /// `key:`, without its colon.
    Label(&'a str),
    Number(&'a str),
    /// One character that means something; `.` is `&.` too, `:` is `::`, and `~` any other.
    Sign(u8),
    /// The end of a line.
    Line,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Token<'a> {
    pub what: What<'a>,
    pub line: u32,
    /// There is a space before.
    pub spaced: bool,
    /// As it is written.
    pub source: &'a str,
    /// The lines of the document it begins (`<<~EOS`).
    pub document: Option<&'a str>,
}

/// More texts than that, one computed in another, are nobody's formula.
const DEEPEST: usize = 32;

/// Whether what follows this word is a value, and cannot be `if` something.
pub(crate) fn is_open_ended(word: &str) -> bool {
    let words = [
        "if", "unless", "while", "until", "and", "or", "not", "when", "in", "then", "do", "else",
        "elsif", "case",
    ];
    words.contains(&word)
}

/// The tokens of `text`; else the line where it is not what it seems.
pub(crate) fn tokens(text: &str) -> Result<Vec<Token<'_>>, u32> {
    let mut lexer = Lexer {
        text,
        bytes: text.as_bytes(),
        at: 0,
        line: 1,
        documents: Vec::new(),
        found: Vec::new(),
    };
    lexer.run()?;
    Ok(lexer.found)
}

struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
    line: u32,
    /// The documents (`<<~EOS`) that begin at the next line: how each ends, and whether that
    /// can be indented; then the token that begins it.
    documents: Vec<(&'a str, bool, usize)>,
    found: Vec<Token<'a>>,
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn closing(open: u8) -> u8 {
    match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        other => other,
    }
}

impl<'a> Lexer<'a> {
    fn peek(&self, more: usize) -> u8 {
        self.bytes.get(self.at + more).copied().unwrap_or(0)
    }

    /// Goes to the end of the word.
    fn word(&mut self) -> &'a str {
        let start = self.at;
        while is_word(self.peek(0)) {
            self.at += 1;
        }
        &self.text[start..self.at]
    }

    /// What is left of the line, without its end; goes after it.
    fn rest_of_line(&mut self) -> &'a str {
        let rest = &self.text[self.at..];
        let end = rest.find('\n');
        self.at += end.map_or(rest.len(), |end| end + 1);
        self.line += u32::from(end.is_some());
        let line = &rest[..end.unwrap_or(rest.len())];
        line.strip_suffix('\r').unwrap_or(line)
    }

    /// Whether what was just before is a value: then `/` divides, and `%` too.
    fn after_value(&self, spaced: bool) -> bool {
        match self.found.last().map(|token| token.what) {
            None | Some(What::Line | What::Label(_)) => false,
            Some(What::Sign(sign)) => matches!(sign, b')' | b']' | b'}'),
            // `sub /x/, "y"`: a method, and what it is given.
            Some(What::Word(word)) => {
                !is_open_ended(word) && !(spaced && !self.peek(1).is_ascii_whitespace())
            }
            Some(_) => true,
        }
    }

    fn run(&mut self) -> Result<(), u32> {
        let mut spaced = false;
        while self.at < self.bytes.len() {
            let (start, line) = (self.at, self.line);
            let begins_line = start == 0 || self.bytes[start - 1] == b'\n';
            let rest = &self.text[start.min(self.text.len())..];
            if begins_line {
                if rest.starts_with("__END__") && matches!(self.peek(7), 0 | b'\r' | b'\n') {
                    break;
                }
                if rest.starts_with("=begin") {
                    while !self.rest_of_line().starts_with("=end") {
                        if self.at == self.bytes.len() {
                            return Err(line);
                        }
                    }
                    continue;
                }
            }
            let what = match self.bytes[start] {
                b' ' | b'\t' | b'\r' => {
                    self.at += 1;
                    spaced = true;
                    continue;
                }
                b'\\' if matches!(self.peek(1), b'\n' | b'\r') => {
                    self.rest_of_line();
                    spaced = true;
                    continue;
                }
                b'#' => {
                    while !matches!(self.peek(0), b'\n' | 0) {
                        self.at += 1;
                    }
                    // A zero in the middle of it.
                    if self.at < self.bytes.len() && self.peek(0) == 0 {
                        return Err(line);
                    }
                    continue;
                }
                b'\n' => {
                    self.at += 1;
                    self.line += 1;
                    self.documents()?;
                    What::Line
                }
                quote @ (b'"' | b'`') => self.quoted(quote, quote, true)?,
                b'\'' => self.quoted(b'\'', b'\'', false)?,
                b'0'..=b'9' => {
                    while is_word(self.peek(0))
                        || (self.peek(0) == b'.' && self.peek(1).is_ascii_digit())
                    {
                        self.at += 1;
                    }
                    What::Number(&self.text[start..self.at])
                }
                b'@' | b'$' => {
                    // `$!`: one character, whatever it is.
                    while self.peek(0) == b'@' {
                        self.at += 1;
                    }
                    if self.peek(0) == b'$' {
                        self.at += 1;
                        if self.peek(0).is_ascii_punctuation() && self.peek(0) != b'_' {
                            self.at += 1;
                        }
                    }
                    self.word();
                    What::Other
                }
                b':' => self.colon()?,
                b'?' if !self.after_value(spaced) && self.peek(1).is_ascii_graphic() => {
                    // `?"` is the text of one character.
                    self.at += 2;
                    What::Other
                }
                b'/' if !self.after_value(spaced) => self.pattern(b'/', b'/')?,
                b'%' if !self.after_value(spaced) => self.percent()?,
                b'<' => match self.document() {
                    true => What::Other,
                    false => self.sign(b'<'),
                },
                byte if is_word(byte) => self.name(),
                byte => self.sign(byte),
            };
            // One end for several empty lines.
            let last = self.found.last().map(|token| token.what);
            if what != What::Line || !matches!(last, None | Some(What::Line)) {
                let source = self.text.get(start..self.at).unwrap_or_default();
                self.found.push(Token {
                    what,
                    line,
                    spaced,
                    source,
                    document: None,
                });
            }
            spaced = false;
        }
        match self.documents.is_empty() {
            true => Ok(()),
            false => Err(self.line),
        }
    }

    /// `name`, `name?` or `name:`.
    fn name(&mut self) -> What<'a> {
        let start = self.at;
        self.word();
        if matches!(self.peek(0), b'?' | b'!') && !matches!(self.peek(1), b'=' | b'~') {
            self.at += 1;
        }
        let word = &self.text[start..self.at];
        if self.peek(0) == b':' && self.peek(1) != b':' {
            self.at += 1;
            return What::Label(word);
        }
        What::Word(word)
    }

    /// `:symbol`, `:"symbol"`, `::`, or the second part of `a ? b : c`.
    fn colon(&mut self) -> Result<What<'a>, u32> {
        self.at += 1;
        Ok(match self.peek(0) {
            b':' => {
                self.at += 1;
                What::Sign(b':')
            }
            quote @ (b'"' | b'\'') => {
                self.quoted(quote, quote, quote == b'"')?;
                What::Other
            }
            byte if is_word(byte) && !byte.is_ascii_digit() => {
                let word = self.word();
                if matches!(self.peek(0), b'?' | b'!') {
                    self.at += 1;
                }
                What::Symbol(word)
            }
            _ => What::Sign(b'~'),
        })
    }

    /// An operator, or a mark: the longest there is.
    fn sign(&mut self, byte: u8) -> What<'a> {
        const LONGER: [&str; 30] = [
            "<=>", "===", "**=", "||=", "&&=", "<<=", ">>=", "...", "==", "=>", "=~", "!=", "!~",
            "&&", "||", "&.", "<<", ">>", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "|=", "^=",
            "->", "**", "..",
        ];
        let rest = &self.bytes[self.at..];
        if let Some(sign) = LONGER.iter().find(|s| rest.starts_with(s.as_bytes())) {
            self.at += sign.len();
            return What::Sign(if *sign == "&." { b'.' } else { b'~' });
        }
        self.at += 1;
        What::Sign(match byte {
            b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'.' | b'=' | b'<' | b'|' => {
                byte
            }
            _ => b'~',
        })
    }

    /// The text that `open` begins, nested when it is a bracket.
    fn quoted(&mut self, open: u8, close: u8, computes: bool) -> Result<What<'a>, u32> {
        /// What the end is looked for in: a text, or what is computed in it.
        enum In {
            Text {
                open: u8,
                close: u8,
                computes: bool,
                depth: usize,
            },
            Code {
                depth: usize,
            },
        }
        let text = |open, close, computes| In::Text {
            open,
            close,
            computes,
            depth: 0,
        };
        let line = self.line;
        self.at += 1;
        let start = self.at;
        let mut plain = true;
        let mut within = vec![text(open, close, computes)];
        while let Some(last) = within.last_mut() {
            let Some(&byte) = self.bytes.get(self.at) else {
                return Err(line);
            };
            self.at += 1;
            self.line += u32::from(byte == b'\n');
            let mut inner = None;
            match last {
                In::Text {
                    open,
                    close,
                    computes,
                    depth,
                } => {
                    if byte == b'\\' {
                        plain = false;
                        self.line += u32::from(self.peek(0) == b'\n');
                        self.at += 1;
                    } else if byte == *close {
                        match depth {
                            0 => drop(within.pop()),
                            _ => *depth -= 1,
                        }
                    } else if byte == *open {
                        *depth += 1;
                    } else if byte == b'#' && *computes && self.peek(0) == b'{' {
                        plain = false;
                        self.at += 1;
                        inner = Some(In::Code { depth: 0 });
                    }
                }
                In::Code { depth } => match byte {
                    b'{' => *depth += 1,
                    b'}' if *depth > 0 => *depth -= 1,
                    b'}' => drop(within.pop()),
                    b'"' | b'`' => inner = Some(text(byte, byte, true)),
                    b'\'' => inner = Some(text(byte, byte, false)),
                    _ => {}
                },
            }
            if let Some(inner) = inner {
                if within.len() == DEEPEST {
                    return Err(line);
                }
                within.push(inner);
            }
        }
        let inside = self.text.get(start..self.at - 1);
        Ok(match inside {
            Some(inside) if plain && open != b'`' => What::Text(inside),
            _ => What::Other,
        })
    }

    /// `/pattern/i`, or what `%r` begins.
    fn pattern(&mut self, open: u8, close: u8) -> Result<What<'a>, u32> {
        self.quoted(open, close, true)?;
        self.word();
        Ok(What::Other)
    }

    /// `%w[a b]`, `%q(text)`, `%r{pattern}`.
    fn percent(&mut self) -> Result<What<'a>, u32> {
        let letter = self.peek(1);
        let open = match letter {
            b'(' | b'[' | b'{' | b'<' | b'|' | b'!' => letter,
            b'w' | b'W' | b'i' | b'I' | b'q' | b'Q' | b'r' | b's' | b'x'
                if self.peek(2).is_ascii_punctuation() =>
            {
                self.at += 1;
                self.peek(1)
            }
            _ => return Ok(self.sign(b'%')),
        };
        self.at += 1;
        let close = closing(open);
        Ok(match letter {
            b'r' => self.pattern(open, close)?,
            b'q' => self.quoted(open, close, false)?,
            b'w' | b'i' | b's' => {
                self.quoted(open, close, false)?;
                What::Other
            }
            b'W' | b'I' | b'x' => {
                self.quoted(open, close, true)?;
                What::Other
            }
            _ => self.quoted(open, close, true)?,
        })
    }

    /// `<<~EOS`, `<<-"EOS"`, `<<EOS`: what the lines after this one are, until `EOS`.
    fn document(&mut self) -> bool {
        if self.peek(1) != b'<' {
            return false;
        }
        let mut at = self.at + 2;
        let byte = |at: usize| self.bytes.get(at).copied().unwrap_or(0);
        let indented = matches!(byte(at), b'~' | b'-');
        at += usize::from(indented);
        let quote = Some(byte(at)).filter(|b| matches!(b, b'"' | b'\'' | b'`'));
        at += usize::from(quote.is_some());
        let start = at;
        while is_word(byte(at)) {
            at += 1;
        }
        // `x <<name` is an operator, unless it is in capitals.
        let named = byte(start).is_ascii_uppercase() || (indented && at > start);
        if !named || quote.is_some_and(|quote| byte(at) != quote) {
            return false;
        }
        self.documents
            .push((&self.text[start..at], indented, self.found.len()));
        self.at = at + usize::from(quote.is_some());
        true
    }

    /// Passes over the documents that begin on this line.
    fn documents(&mut self) -> Result<(), u32> {
        for (end, indented, token) in std::mem::take(&mut self.documents) {
            let begins = self.line;
            let start = self.at;
            loop {
                let stop = self.at;
                if self.at == self.bytes.len() {
                    return Err(begins);
                }
                let line = self.rest_of_line();
                let line = if indented { line.trim_start() } else { line };
                if line == end {
                    if let Some(token) = self.found.get_mut(token) {
                        token.document = self.text.get(start..stop);
                    }
                    break;
                }
            }
        }
        Ok(())
    }
}

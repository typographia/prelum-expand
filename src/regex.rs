//! A bounded POSIX-ERE-style matcher for pdfTeX's `\pdfmatch`.

const MAX_STATES: usize = 2048;

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Literal(u8),
    Any,
    Class { negated: bool, ranges: Vec<(u8, u8)> },
    Start,
    End,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Repeat { node: Box<Node>, min: usize, max: Option<usize> },
    Group { index: usize, node: Box<Node> },
    Backref(usize),
}

pub(crate) struct Regex {
    node: Node,
    groups: usize,
    icase: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Captures {
    groups: Vec<Option<(usize, usize)>>,
}

impl Captures {
    pub(crate) fn range(&self, index: usize) -> Option<(usize, usize)> {
        self.groups.get(index).copied().flatten()
    }
}

struct Parser<'a> {
    pattern: &'a [u8],
    at: usize,
    groups: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.pattern.get(self.at).copied()
    }

    fn parse(mut self) -> Result<(Node, usize), ()> {
        let node = self.alternation()?;
        if self.at != self.pattern.len() {
            return Err(());
        }
        Ok((node, self.groups))
    }

    fn alternation(&mut self) -> Result<Node, ()> {
        let mut branches = vec![self.sequence()?];
        while self.peek() == Some(b'|') {
            self.at += 1;
            branches.push(self.sequence()?);
        }
        if branches.len() == 1 {
            Ok(branches.remove(0))
        } else {
            Ok(Node::Alt(branches))
        }
    }

    fn sequence(&mut self) -> Result<Node, ()> {
        let mut parts = Vec::new();
        loop {
            match self.peek() {
                None | Some(b'|') | Some(b')') => break,
                _ => parts.push(self.repeat()?),
            }
        }
        match parts.len() {
            0 => Ok(Node::Empty),
            1 => Ok(parts.remove(0)),
            _ => Ok(Node::Seq(parts)),
        }
    }

    fn repeat(&mut self) -> Result<Node, ()> {
        let mut node = self.atom()?;
        while let Some(ch) = self.peek() {
            match ch {
                b'*' => {
                    self.at += 1;
                    node = Node::Repeat {
                        node: Box::new(node),
                        min: 0,
                        max: None,
                    };
                }
                b'+' => {
                    self.at += 1;
                    node = Node::Repeat {
                        node: Box::new(node),
                        min: 1,
                        max: None,
                    };
                }
                b'?' => {
                    self.at += 1;
                    node = Node::Repeat {
                        node: Box::new(node),
                        min: 0,
                        max: Some(1),
                    };
                }
                b'{' => {
                    let save = self.at;
                    match self.interval() {
                        Some((min, max)) => {
                            node = Node::Repeat {
                                node: Box::new(node),
                                min,
                                max,
                            };
                        }
                        None => {
                            self.at = save;
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
        Ok(node)
    }

    fn interval(&mut self) -> Option<(usize, Option<usize>)> {
        self.at += 1;
        let min = self.number()?;
        let max = match self.peek()? {
            b'}' => {
                self.at += 1;
                Some(min)
            }
            b',' => {
                self.at += 1;
                if self.peek()? == b'}' {
                    self.at += 1;
                    None
                } else {
                    let max = self.number()?;
                    if self.peek()? != b'}' || max < min {
                        return None;
                    }
                    self.at += 1;
                    Some(max)
                }
            }
            _ => return None,
        };
        if min > 1024 || max.is_some_and(|m| m > 1024) {
            return None;
        }
        Some((min, max))
    }

    fn number(&mut self) -> Option<usize> {
        let start = self.at;
        let mut value = 0usize;
        while let Some(ch) = self.peek() {
            if !ch.is_ascii_digit() {
                break;
            }
            value = value.checked_mul(10)?.checked_add(usize::from(ch - b'0'))?;
            self.at += 1;
        }
        (self.at > start).then_some(value)
    }

    fn atom(&mut self) -> Result<Node, ()> {
        let ch = self.peek().ok_or(())?;
        self.at += 1;
        match ch {
            b'^' => Ok(Node::Start),
            b'$' => Ok(Node::End),
            b'.' => Ok(Node::Any),
            b'(' => {
                self.groups += 1;
                let index = self.groups;
                let inner = self.alternation()?;
                if self.peek() != Some(b')') {
                    return Err(());
                }
                self.at += 1;
                Ok(Node::Group {
                    index,
                    node: Box::new(inner),
                })
            }
            b'[' => self.class(),
            b'\\' => {
                let escaped = self.peek().ok_or(())?;
                self.at += 1;
                if (b'1'..=b'9').contains(&escaped) {
                    Ok(Node::Backref(usize::from(escaped - b'0')))
                } else {
                    Ok(Node::Literal(match escaped {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        other => other,
                    }))
                }
            }
            b'*' | b'+' | b'?' => Err(()),
            other => Ok(Node::Literal(other)),
        }
    }

    fn class(&mut self) -> Result<Node, ()> {
        let mut negated = false;
        if self.peek() == Some(b'^') {
            negated = true;
            self.at += 1;
        }
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let ch = self.peek().ok_or(())?;
            if ch == b']' && !first {
                self.at += 1;
                break;
            }
            first = false;
            if ch == b'[' && self.pattern.get(self.at + 1) == Some(&b':') {
                if let Some((end, class)) = self.posix_class() {
                    ranges.extend(class);
                    self.at = end;
                    continue;
                }
            }
            let start = self.class_byte()?;
            let end = if self.peek() == Some(b'-')
                && self.pattern.get(self.at + 1).is_some_and(|c| *c != b']')
            {
                self.at += 1;
                self.class_byte()?
            } else {
                start
            };
            if end < start {
                return Err(());
            }
            ranges.push((start, end));
        }
        Ok(Node::Class { negated, ranges })
    }

    fn class_byte(&mut self) -> Result<u8, ()> {
        let ch = self.peek().ok_or(())?;
        self.at += 1;
        if ch != b'\\' {
            return Ok(ch);
        }
        let escaped = self.peek().ok_or(())?;
        self.at += 1;
        Ok(match escaped {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            other => other,
        })
    }

    fn posix_class(&self) -> Option<(usize, Vec<(u8, u8)>)> {
        let rest = &self.pattern[self.at + 2..];
        let close = rest.windows(2).position(|w| w == b":]")?;
        let name = &rest[..close];
        let ranges = match name {
            b"alpha" => vec![(b'A', b'Z'), (b'a', b'z')],
            b"lower" => vec![(b'a', b'z')],
            b"upper" => vec![(b'A', b'Z')],
            b"digit" => vec![(b'0', b'9')],
            b"alnum" => vec![(b'0', b'9'), (b'A', b'Z'), (b'a', b'z')],
            b"xdigit" => vec![(b'0', b'9'), (b'A', b'F'), (b'a', b'f')],
            b"space" => vec![(b'\t', b'\r'), (b' ', b' ')],
            b"blank" => vec![(b'\t', b'\t'), (b' ', b' ')],
            b"word" => vec![(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'_', b'_')],
            b"punct" => vec![
                (b'!', b'/'),
                (b':', b'@'),
                (b'[', b'`'),
                (b'{', b'~'),
            ],
            b"print" => vec![(b' ', b'~')],
            b"graph" => vec![(b'!', b'~')],
            b"cntrl" => vec![(0, 31), (127, 127)],
            _ => return None,
        };
        Some((self.at + 2 + close + 2, ranges))
    }
}

#[derive(Clone, Debug)]
struct State {
    pos: usize,
    caps: Vec<Option<(usize, usize)>>,
}

struct Matcher<'a> {
    text: &'a [u8],
    icase: bool,
    budget: usize,
}

impl<'a> Matcher<'a> {
    fn equal(&self, a: u8, b: u8) -> bool {
        if self.icase {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    }

    fn class_matches(&self, negated: bool, ranges: &[(u8, u8)], byte: u8) -> bool {
        let probe = |value: u8| ranges.iter().any(|(start, end)| (*start..=*end).contains(&value));
        let found = probe(byte) || (self.icase && probe(byte.to_ascii_lowercase()) || (self.icase && probe(byte.to_ascii_uppercase())));
        found != negated
    }

    fn eval(&mut self, node: &Node, state: State) -> Vec<State> {
        if self.budget == 0 {
            return Vec::new();
        }
        self.budget -= 1;
        match node {
            Node::Empty => vec![state],
            Node::Start => (state.pos == 0).then_some(state).into_iter().collect(),
            Node::End => (state.pos == self.text.len())
                .then_some(state)
                .into_iter()
                .collect(),
            Node::Any => {
                if state.pos < self.text.len() {
                    vec![State {
                        pos: state.pos + 1,
                        caps: state.caps,
                    }]
                } else {
                    Vec::new()
                }
            }
            Node::Literal(want) => {
                let Some(&got) = self.text.get(state.pos) else {
                    return Vec::new();
                };
                if self.equal(got, *want) {
                    vec![State {
                        pos: state.pos + 1,
                        caps: state.caps,
                    }]
                } else {
                    Vec::new()
                }
            }
            Node::Class { negated, ranges } => {
                let Some(&got) = self.text.get(state.pos) else {
                    return Vec::new();
                };
                if self.class_matches(*negated, ranges, got) {
                    vec![State {
                        pos: state.pos + 1,
                        caps: state.caps,
                    }]
                } else {
                    Vec::new()
                }
            }
            Node::Backref(index) => {
                let Some(Some((start, end))) = state.caps.get(*index).copied() else {
                    return Vec::new();
                };
                let len = end - start;
                if state.pos + len > self.text.len() {
                    return Vec::new();
                }
                for offset in 0..len {
                    if !self.equal(self.text[start + offset], self.text[state.pos + offset]) {
                        return Vec::new();
                    }
                }
                vec![State {
                    pos: state.pos + len,
                    caps: state.caps,
                }]
            }
            Node::Seq(parts) => {
                let mut states = vec![state];
                for part in parts {
                    let mut next = Vec::new();
                    for item in states {
                        next.extend(self.eval(part, item));
                        if next.len() > MAX_STATES || self.budget == 0 {
                            break;
                        }
                    }
                    if next.is_empty() {
                        return Vec::new();
                    }
                    states = next;
                }
                states
            }
            Node::Alt(branches) => {
                let mut states = Vec::new();
                for branch in branches {
                    states.extend(self.eval(branch, state.clone()));
                    if states.len() > MAX_STATES || self.budget == 0 {
                        break;
                    }
                }
                states
            }
            Node::Group { index, node } => {
                let start = state.pos;
                let mut out = Vec::new();
                for mut next in self.eval(node, state) {
                    if let Some(slot) = next.caps.get_mut(*index) {
                        *slot = Some((start, next.pos));
                    }
                    out.push(next);
                }
                out
            }
            Node::Repeat { node, min, max } => {
                let limit = max.unwrap_or_else(|| min.saturating_add(self.text.len()).saturating_add(1));
                let mut results = Vec::new();
                let mut current = vec![state];
                if *min == 0 {
                    results.extend(current.clone());
                }
                for count in 0..limit {
                    if current.is_empty() || self.budget == 0 {
                        break;
                    }
                    let mut next = Vec::new();
                    for item in &current {
                        for produced in self.eval(node, item.clone()) {
                            if !next.iter().any(|seen: &State| {
                                seen.pos == produced.pos && seen.caps == produced.caps
                            }) {
                                next.push(produced);
                            }
                            if next.len() > MAX_STATES {
                                break;
                            }
                        }
                    }
                    if next.is_empty() {
                        break;
                    }
                    if count + 1 >= *min {
                        results.extend(next.clone());
                    }
                    current = next;
                }
                results
            }
        }
    }
}

impl Regex {
    pub(crate) fn compile(pattern: &[u8], icase: bool) -> Result<Self, ()> {
        let (node, groups) = Parser {
            pattern,
            at: 0,
            groups: 0,
        }
        .parse()?;
        Ok(Self { node, groups, icase })
    }

    pub(crate) fn find(&self, text: &[u8], subcount: usize) -> Option<Captures> {
        for start in 0..=text.len() {
            let state = State {
                pos: start,
                caps: vec![None; self.groups + 1],
            };
            let mut matcher = Matcher {
                text,
                icase: self.icase,
                budget: 200_000,
            };
            let states = matcher.eval(&self.node, state);
            let Some(best) = states.into_iter().max_by_key(|state| state.pos) else {
                continue;
            };
            let mut groups = best.caps;
            groups.truncate(subcount);
            if let Some(slot) = groups.first_mut() {
                *slot = Some((start, best.pos));
            }
            return Some(Captures { groups });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Regex;

    fn matches(pattern: &str, text: &str, icase: bool) -> bool {
        Regex::compile(pattern.as_bytes(), icase)
            .expect("pattern compiles")
            .find(text.as_bytes(), 10)
            .is_some()
    }

    #[test]
    fn anchors_and_quantifiers() {
        assert!(matches("^-*[0-9]+ *$", "12", false));
        assert!(matches("^-*[0-9]+ *$", "---42  ", false));
        assert!(!matches("^-*[0-9]+ *$", "4x", false));
        assert!(!matches("^\\d", "x", false));
    }

    #[test]
    fn groups_alternation_and_dimension_pattern() {
        let pattern = "^([0-9]+([.,][0-9]+)?|[.,][0-9]+)(em|ex|cm|mm|in|pc|pt|dd|cc|bp|sp|nd|nc|px)? *$";
        assert!(matches(pattern, "12.5pt", false));
        assert!(matches(pattern, ",5", false));
        assert!(!matches(pattern, "12.5zz", false));
        let regex = Regex::compile(pattern.as_bytes(), false).unwrap();
        let caps = regex.find(b"12.5pt", 10).unwrap();
        assert_eq!(caps.range(0), Some((0, 6)));
        assert_eq!(caps.range(1), Some((0, 4)));
        assert_eq!(caps.range(3), Some((4, 6)));
    }

    #[test]
    fn icase_intervals_and_posix_classes() {
        assert!(matches("abc", "ABC", true));
        assert!(matches("a{2,3}", "aaa", false));
        assert!(!matches("a{2,3}", "a", false));
        assert!(matches("[[:digit:]]+", "123", false));
        assert!(matches("[^a-c]", "z", false));
        assert!(Regex::compile(b"[", false).is_err());
        assert!(Regex::compile(b"(", false).is_err());
    }
}

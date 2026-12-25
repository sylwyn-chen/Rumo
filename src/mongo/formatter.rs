use anyhow::{bail, Result};

const INLINE_OBJECT_MAX_LEN: usize = 46;
const INLINE_ARRAY_MAX_LEN: usize = 54;
const INLINE_CALL_MAX_LEN: usize = 76;
const INDENT_SPACES: usize = 2;
const MAX_FORMAT_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Comment {
    text: String,
    is_block: bool,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    line: usize,
    leading_comments: Vec<Comment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Comma,
    Dot,
    Semicolon,
    StringLit(String),
    Number(String),
    Regex(String),
    Ident(String),
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut next = idx + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

fn lex_shell(input: &str) -> Result<(Vec<Token>, Vec<Comment>)> {
    let bytes = input.as_bytes();
    let mut tokens: Vec<Token> = Vec::new();
    let mut pending_comments: Vec<Comment> = Vec::new();
    let mut i = 0;
    let mut line = 1usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            pending_comments.push(Comment {
                text: input[start..i].trim_end().to_string(),
                is_block: false,
            });
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                bail!("存在未闭合的块注释 `/*`");
            }
            pending_comments.push(Comment {
                text: input[start..i].to_string(),
                is_block: true,
            });
            continue;
        }

        let tok_line = line;
        let kind = match b {
            b'{' => {
                i += 1;
                TokenKind::LBrace
            }
            b'}' => {
                i += 1;
                TokenKind::RBrace
            }
            b'[' => {
                i += 1;
                TokenKind::LBracket
            }
            b']' => {
                i += 1;
                TokenKind::RBracket
            }
            b'(' => {
                i += 1;
                TokenKind::LParen
            }
            b')' => {
                i += 1;
                TokenKind::RParen
            }
            b':' => {
                i += 1;
                TokenKind::Colon
            }
            b',' => {
                i += 1;
                TokenKind::Comma
            }
            b'.' => {
                i += 1;
                TokenKind::Dot
            }
            b';' => {
                i += 1;
                TokenKind::Semicolon
            }
            b'\'' | b'"' => {
                let start = i;
                let quote = b;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    if bytes[i] == b'\\' {
                        i += 1;
                        if i < bytes.len() {
                            if bytes[i] == b'\n' {
                                line += 1;
                            }
                            i = next_char_boundary(input, i);
                        }
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i = next_char_boundary(input, i);
                }
                if !closed {
                    bail!("存在未闭合的字符串字面量");
                }
                TokenKind::StringLit(input[start..i].to_string())
            }
            b'/' => {
                let start = i;
                i += 1;
                let mut closed = false;
                let mut in_class = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        bail!("存在未闭合的正则表达式字面量");
                    }
                    if bytes[i] == b'\\' {
                        i += 1;
                        if i < bytes.len() {
                            i = next_char_boundary(input, i);
                        }
                        continue;
                    }
                    if bytes[i] == b'[' {
                        in_class = true;
                    } else if bytes[i] == b']' {
                        in_class = false;
                    } else if bytes[i] == b'/' && !in_class {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i = next_char_boundary(input, i);
                }
                if !closed {
                    bail!("存在未闭合的正则表达式字面量");
                }
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                TokenKind::Regex(input[start..i].to_string())
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                if b == b'-' {
                    i += 1;
                    if i >= bytes.len() || !bytes[i].is_ascii_digit() {
                        bail!("无效的数字字面量 `-`");
                    }
                }
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit()
                        || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
                {
                    if matches!(bytes[i], b'+' | b'-')
                        && !matches!(bytes[i - 1], b'e' | b'E')
                    {
                        break;
                    }
                    i += 1;
                }
                TokenKind::Number(input[start..i].to_string())
            }
            _ => {
                let ch = input[i..].chars().next().unwrap();
                if ch.is_alphabetic() || ch == '_' || ch == '$' {
                    let start = i;
                    i += ch.len_utf8();
                    while i < bytes.len() {
                        let c2 = input[i..].chars().next().unwrap();
                        if c2.is_alphanumeric() || c2 == '_' || c2 == '$' {
                            i += c2.len_utf8();
                        } else {
                            break;
                        }
                    }
                    TokenKind::Ident(input[start..i].to_string())
                } else {
                    bail!("无法识别的字符 `{ch}`");
                }
            }
        };

        tokens.push(Token {
            kind,
            line: tok_line,
            leading_comments: std::mem::take(&mut pending_comments),
        });
    }

    Ok((tokens, pending_comments))
}

#[derive(Debug, Clone)]
enum Expr {
    Object {
        entries: Vec<ObjectEntry>,
        inner_trailing_comments: Vec<Comment>,
    },
    Array {
        items: Vec<ArrayItem>,
        inner_trailing_comments: Vec<Comment>,
    },
    Call {
        callee: Box<Expr>,
        open_comments: Vec<Comment>,
        args: Vec<CallArg>,
        inner_trailing_comments: Vec<Comment>,
    },
    Member {
        object: Box<Expr>,
        leading_comments: Vec<Comment>,
        property: String,
    },
    Index {
        object: Box<Expr>,
        leading_comments: Vec<Comment>,
        index: Box<Expr>,
        trailing_comments: Vec<Comment>,
    },
    New {
        comments: Vec<Comment>,
        inner: Box<Expr>,
    },
    Ident(String),
    StringLit(String),
    Number(String),
    Regex(String),
}

#[derive(Debug, Clone)]
struct CallArg {
    leading_comments: Vec<Comment>,
    expr: Expr,
    trailing_comments: Vec<Comment>,
}

#[derive(Debug, Clone)]
struct ObjectEntry {
    leading_comments: Vec<Comment>,
    key: String,
    value: Expr,
    trailing_comments: Vec<Comment>,
}

#[derive(Debug, Clone)]
struct ArrayItem {
    leading_comments: Vec<Comment>,
    value: Expr,
    trailing_comments: Vec<Comment>,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_kind(&self) -> Option<&TokenKind> {
        self.peek().map(|t| &t.kind)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn enter_nested(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_FORMAT_DEPTH {
            bail!("语句嵌套层级超过上限（最多 {MAX_FORMAT_DEPTH} 层）");
        }
        Ok(())
    }

    fn exit_nested(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_expr(&mut self) -> Result<Expr> {
        self.enter_nested()?;
        let res = self.parse_expr_inner();
        self.exit_nested();
        res
    }

    fn parse_expr_inner(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek_kind() {
                Some(TokenKind::Dot) => {
                    let dot_tok = self.next().unwrap();
                    let Some(tok) = self.next() else {
                        bail!("`.` 后缺少属性或方法名");
                    };
                    let mut leading_comments = dot_tok.leading_comments;
                    leading_comments.extend(tok.leading_comments);
                    let TokenKind::Ident(prop) = tok.kind else {
                        bail!("`.` 后预期标识符，遇到: {:?}", tok.kind);
                    };
                    expr = Expr::Member {
                        object: Box::new(expr),
                        leading_comments,
                        property: prop,
                    };
                }
                Some(TokenKind::LParen) => {
                    let (open_comments, args, inner_trailing_comments) = self.parse_call_args()?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        open_comments,
                        args,
                        inner_trailing_comments,
                    };
                }
                Some(TokenKind::LBracket) => {
                    let open_tok = self.next().unwrap();
                    let mut leading_comments = open_tok.leading_comments;
                    if let Some(first_inner) = self.peek() {
                        leading_comments.extend(first_inner.leading_comments.clone());
                    }
                    let index = self.parse_expr()?;
                    let Some(close_tok) = self.next() else {
                        bail!("缺少闭合 `]`");
                    };
                    if close_tok.kind != TokenKind::RBracket {
                        bail!("缺少闭合 `]`");
                    }
                    expr = Expr::Index {
                        object: Box::new(expr),
                        leading_comments,
                        index: Box::new(index),
                        trailing_comments: close_tok.leading_comments,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        let Some(tok) = self.next() else {
            bail!("表达式意外结束");
        };
        match tok.kind {
            TokenKind::LBrace => self.parse_object(),
            TokenKind::LBracket => self.parse_array(),
            TokenKind::StringLit(s) => Ok(Expr::StringLit(s)),
            TokenKind::Number(n) => Ok(Expr::Number(n)),
            TokenKind::Regex(r) => Ok(Expr::Regex(r)),
            TokenKind::Ident(id) => {
                if id == "new" {
                    let comments = self
                        .peek()
                        .map(|t| t.leading_comments.clone())
                        .unwrap_or_default();
                    let inner = self.parse_expr()?;
                    Ok(Expr::New {
                        comments,
                        inner: Box::new(inner),
                    })
                } else {
                    Ok(Expr::Ident(id))
                }
            }
            other => bail!("意外的符号: {other:?}"),
        }
    }

    fn parse_call_args(&mut self) -> Result<(Vec<Comment>, Vec<CallArg>, Vec<Comment>)> {
        let Some(open_tok) = self.next() else {
            bail!("缺少 `(`");
        };
        if open_tok.kind != TokenKind::LParen {
            bail!("缺少 `(`");
        }
        let open_comments = open_tok.leading_comments;
        let mut args: Vec<CallArg> = Vec::new();
        let inner_trailing_comments;
        loop {
            if matches!(self.peek_kind(), Some(TokenKind::RParen)) {
                let close = self.next().unwrap();
                inner_trailing_comments = close.leading_comments;
                break;
            }
            if !args.is_empty() {
                let Some(comma_tok) = self.next() else {
                    bail!("参数间缺少 `,`");
                };
                if comma_tok.kind != TokenKind::Comma {
                    bail!("参数间缺少 `,`");
                }
                if !comma_tok.leading_comments.is_empty() {
                    if let Some(prev) = args.last_mut() {
                        prev.trailing_comments.extend(comma_tok.leading_comments);
                    }
                }
                if matches!(self.peek_kind(), Some(TokenKind::RParen)) {
                    let close = self.next().unwrap();
                    inner_trailing_comments = close.leading_comments;
                    break;
                }
            }
            let leading_comments = self
                .peek()
                .map(|t| t.leading_comments.clone())
                .unwrap_or_default();
            let expr = self.parse_expr()?;
            args.push(CallArg {
                leading_comments,
                expr,
                trailing_comments: Vec::new(),
            });
        }
        Ok((open_comments, args, inner_trailing_comments))
    }

    fn parse_object(&mut self) -> Result<Expr> {
        let mut entries: Vec<ObjectEntry> = Vec::new();
        let inner_trailing_comments;
        loop {
            if matches!(self.peek_kind(), Some(TokenKind::RBrace)) {
                let close = self.next().unwrap();
                inner_trailing_comments = close.leading_comments;
                break;
            }
            if !entries.is_empty() {
                match self.next() {
                    Some(tok) if tok.kind == TokenKind::Comma => {
                        if !tok.leading_comments.is_empty() {
                            if let Some(prev) = entries.last_mut() {
                                prev.trailing_comments.extend(tok.leading_comments);
                            }
                        }
                        if matches!(self.peek_kind(), Some(TokenKind::RBrace)) {
                            let close = self.next().unwrap();
                            inner_trailing_comments = close.leading_comments;
                            break;
                        }
                    }
                    Some(tok) => bail!("对象字段间缺少 `,`，遇到: {:?}", tok.kind),
                    None => bail!("对象缺少闭合 `}}`"),
                }
            }

            let Some(key_tok) = self.next() else {
                bail!("对象缺少键名或闭合 `}}`");
            };
            let mut leading_comments = key_tok.leading_comments;
            let key = match key_tok.kind {
                TokenKind::StringLit(s) | TokenKind::Ident(s) | TokenKind::Number(s) => s,
                other => bail!("无效的对象键名: {other:?}"),
            };

            let Some(colon_tok) = self.next() else {
                bail!("对象键名 `{key}` 后缺少 `:`");
            };
            if colon_tok.kind != TokenKind::Colon {
                bail!("对象键名 `{key}` 后缺少 `:`");
            }
            leading_comments.extend(colon_tok.leading_comments);
            if let Some(val_first) = self.peek() {
                leading_comments.extend(val_first.leading_comments.clone());
            }
            let value = self.parse_expr()?;
            entries.push(ObjectEntry {
                leading_comments,
                key,
                value,
                trailing_comments: Vec::new(),
            });
        }
        Ok(Expr::Object {
            entries,
            inner_trailing_comments,
        })
    }

    fn parse_array(&mut self) -> Result<Expr> {
        let mut items: Vec<ArrayItem> = Vec::new();
        let inner_trailing_comments;
        loop {
            if matches!(self.peek_kind(), Some(TokenKind::RBracket)) {
                let close = self.next().unwrap();
                inner_trailing_comments = close.leading_comments;
                break;
            }
            if !items.is_empty() {
                match self.next() {
                    Some(tok) if tok.kind == TokenKind::Comma => {
                        if !tok.leading_comments.is_empty() {
                            if let Some(prev) = items.last_mut() {
                                prev.trailing_comments.extend(tok.leading_comments);
                            }
                        }
                        if matches!(self.peek_kind(), Some(TokenKind::RBracket)) {
                            let close = self.next().unwrap();
                            inner_trailing_comments = close.leading_comments;
                            break;
                        }
                    }
                    Some(tok) => bail!("数组元素间缺少 `,`，遇到: {:?}", tok.kind),
                    None => bail!("数组缺少闭合 `]`"),
                }
            }
            let leading_comments = self
                .peek()
                .map(|t| t.leading_comments.clone())
                .unwrap_or_default();
            let value = self.parse_expr()?;
            items.push(ArrayItem {
                leading_comments,
                value,
                trailing_comments: Vec::new(),
            });
        }
        Ok(Expr::Array {
            items,
            inner_trailing_comments,
        })
    }
}

struct ChainCall<'a> {
    leading_comments: &'a [Comment],
    name: &'a str,
    open_comments: &'a [Comment],
    args: &'a [CallArg],
    inner_trailing_comments: &'a [Comment],
}

fn decompose_method_chain<'a>(expr: &'a Expr) -> (&'a Expr, Vec<ChainCall<'a>>) {
    let mut rev_calls: Vec<ChainCall<'a>> = Vec::new();
    let mut cur = expr;

    while let Expr::Call {
        callee,
        open_comments,
        args,
        inner_trailing_comments,
    } = cur
    {
        if let Expr::Member {
            object,
            leading_comments,
            property,
        } = callee.as_ref()
        {
            if property == "getCollection" && matches!(object.as_ref(), Expr::Ident(id) if id == "db")
            {
                break;
            }
            rev_calls.push(ChainCall {
                leading_comments: leading_comments.as_slice(),
                name: property.as_str(),
                open_comments: open_comments.as_slice(),
                args: args.as_slice(),
                inner_trailing_comments: inner_trailing_comments.as_slice(),
            });
            cur = object.as_ref();
        } else {
            break;
        }
    }

    rev_calls.reverse();
    (cur, rev_calls)
}

fn try_format_inline(expr: &Expr, depth: usize) -> Option<String> {
    match expr {
        Expr::Ident(s) | Expr::StringLit(s) | Expr::Number(s) | Expr::Regex(s) => Some(s.clone()),
        Expr::New { comments, inner } => {
            if !comments.is_empty() {
                return None;
            }
            Some(format!("new {}", try_format_inline(inner, depth)?))
        }
        Expr::Member {
            object,
            leading_comments,
            property,
        } => {
            if !leading_comments.is_empty() {
                return None;
            }
            Some(format!("{}.{}", try_format_inline(object, depth)?, property))
        }
        Expr::Index {
            object,
            leading_comments,
            index,
            trailing_comments,
        } => {
            if !leading_comments.is_empty() || !trailing_comments.is_empty() {
                return None;
            }
            Some(format!(
                "{}[{}]",
                try_format_inline(object, depth)?,
                try_format_inline(index, depth)?
            ))
        }
        Expr::Call {
            callee,
            open_comments,
            args,
            inner_trailing_comments,
        } => {
            if !open_comments.is_empty() || !inner_trailing_comments.is_empty() {
                return None;
            }
            let c = try_format_inline(callee, depth)?;
            let mut formatted_args = Vec::with_capacity(args.len());
            for a in args {
                if !a.leading_comments.is_empty() || !a.trailing_comments.is_empty() {
                    return None;
                }
                formatted_args.push(try_format_inline(&a.expr, depth)?);
            }
            let joined = format!("{c}({})", formatted_args.join(", "));
            if joined.chars().count() <= INLINE_CALL_MAX_LEN {
                Some(joined)
            } else {
                None
            }
        }
        Expr::Object {
            entries,
            inner_trailing_comments,
        } => {
            if !inner_trailing_comments.is_empty() {
                return None;
            }
            if entries.is_empty() {
                return Some("{}".to_string());
            }
            if entries.len() > 1 || depth >= 2 {
                return None;
            }
            let e = &entries[0];
            if !e.leading_comments.is_empty() || !e.trailing_comments.is_empty() {
                return None;
            }
            if matches!(e.value, Expr::Array { ref items, .. } if !items.is_empty() && items.iter().any(|it| matches!(it.value, Expr::Object { .. }))) {
                return None;
            }
            let val = try_format_inline(&e.value, depth + 1)?;
            let candidate = format!("{{ {}: {val} }}", e.key);
            if candidate.chars().count() <= INLINE_OBJECT_MAX_LEN {
                Some(candidate)
            } else {
                None
            }
        }
        Expr::Array {
            items,
            inner_trailing_comments,
        } => {
            if !inner_trailing_comments.is_empty() {
                return None;
            }
            if items.is_empty() {
                return Some("[]".to_string());
            }
            if items.iter().any(|it| {
                !it.leading_comments.is_empty()
                    || !it.trailing_comments.is_empty()
                    || matches!(it.value, Expr::Object { .. } | Expr::Array { .. })
            }) {
                return None;
            }
            let mut parts = Vec::with_capacity(items.len());
            for it in items {
                parts.push(try_format_inline(&it.value, depth + 1)?);
            }
            let candidate = format!("[{}]", parts.join(", "));
            if candidate.chars().count() <= INLINE_ARRAY_MAX_LEN {
                Some(candidate)
            } else {
                None
            }
        }
    }
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn push_comments(out: &mut String, comments: &[Comment], indent: usize) {
    for c in comments {
        push_indent(out, indent);
        if c.is_block && c.text.contains('\n') {
            for (idx, line) in c.text.lines().enumerate() {
                if idx > 0 {
                    out.push('\n');
                    push_indent(out, indent);
                }
                out.push_str(line.trim());
            }
        } else {
            out.push_str(&c.text);
        }
        out.push('\n');
    }
}

fn format_call_args(
    open_comments: &[Comment],
    args: &[CallArg],
    inner_trailing_comments: &[Comment],
    indent: usize,
    out: &mut String,
) {
    let has_any_comments = !open_comments.is_empty()
        || !inner_trailing_comments.is_empty()
        || args
            .iter()
            .any(|a| !a.leading_comments.is_empty() || !a.trailing_comments.is_empty());

    if args.is_empty() && !has_any_comments {
        out.push_str("()");
        return;
    }

    if !has_any_comments {
        if let Some(inline_args) = args
            .iter()
            .map(|a| try_format_inline(&a.expr, 0))
            .collect::<Option<Vec<_>>>()
        {
            let joined = inline_args.join(", ");
            if joined.chars().count() + indent <= INLINE_CALL_MAX_LEN {
                out.push('(');
                out.push_str(&joined);
                out.push(')');
                return;
            }
        }

        if args.len() == 1 {
            out.push('(');
            format_expr(&args[0].expr, indent, out);
            out.push(')');
            return;
        }
    }

    out.push_str("(\n");
    let child_indent = indent + INDENT_SPACES;
    if !open_comments.is_empty() {
        push_comments(out, open_comments, child_indent);
    }
    for (i, arg) in args.iter().enumerate() {
        if !arg.leading_comments.is_empty() {
            push_comments(out, &arg.leading_comments, child_indent);
        }
        push_indent(out, child_indent);
        format_expr(&arg.expr, child_indent, out);
        if i + 1 < args.len() {
            out.push(',');
        }
        out.push('\n');
        if !arg.trailing_comments.is_empty() {
            push_comments(out, &arg.trailing_comments, child_indent);
        }
    }
    if !inner_trailing_comments.is_empty() {
        push_comments(out, inner_trailing_comments, child_indent);
    }
    push_indent(out, indent);
    out.push(')');
}

fn format_expr(expr: &Expr, indent: usize, out: &mut String) {
    let (base, chain) = decompose_method_chain(expr);
    if !chain.is_empty() {
        format_expr(base, indent, out);
        if chain.len() == 1 && chain[0].leading_comments.is_empty() {
            out.push('.');
            out.push_str(chain[0].name);
            format_call_args(
                chain[0].open_comments,
                chain[0].args,
                chain[0].inner_trailing_comments,
                indent,
                out,
            );
        } else {
            let chain_indent = indent + INDENT_SPACES;
            for call in chain {
                out.push('\n');
                if !call.leading_comments.is_empty() {
                    push_comments(out, call.leading_comments, chain_indent);
                }
                push_indent(out, chain_indent);
                out.push('.');
                out.push_str(call.name);
                format_call_args(
                    call.open_comments,
                    call.args,
                    call.inner_trailing_comments,
                    chain_indent,
                    out,
                );
            }
        }
        return;
    }

    match expr {
        Expr::Ident(s) | Expr::StringLit(s) | Expr::Number(s) | Expr::Regex(s) => {
            out.push_str(s);
        }
        Expr::New { comments, inner } => {
            if comments.is_empty() {
                out.push_str("new ");
                format_expr(inner, indent, out);
            } else if comments.iter().all(|c| c.is_block && !c.text.contains('\n')) {
                out.push_str("new ");
                for c in comments {
                    out.push_str(&c.text);
                    out.push(' ');
                }
                format_expr(inner, indent, out);
            } else {
                out.push_str("new\n");
                let child_indent = indent + INDENT_SPACES;
                push_comments(out, comments, child_indent);
                push_indent(out, child_indent);
                format_expr(inner, child_indent, out);
            }
        }
        Expr::Member {
            object,
            leading_comments,
            property,
        } => {
            format_expr(object, indent, out);
            if leading_comments.is_empty() {
                out.push('.');
                out.push_str(property);
            } else {
                let child_indent = indent + INDENT_SPACES;
                out.push('\n');
                push_comments(out, leading_comments, child_indent);
                push_indent(out, child_indent);
                out.push('.');
                out.push_str(property);
            }
        }
        Expr::Index {
            object,
            leading_comments,
            index,
            trailing_comments,
        } => {
            format_expr(object, indent, out);
            if leading_comments.is_empty() && trailing_comments.is_empty() {
                out.push('[');
                format_expr(index, indent, out);
                out.push(']');
            } else {
                let child_indent = indent + INDENT_SPACES;
                out.push_str("[\n");
                if !leading_comments.is_empty() {
                    push_comments(out, leading_comments, child_indent);
                }
                push_indent(out, child_indent);
                format_expr(index, child_indent, out);
                out.push('\n');
                if !trailing_comments.is_empty() {
                    push_comments(out, trailing_comments, child_indent);
                }
                push_indent(out, indent);
                out.push(']');
            }
        }
        Expr::Call {
            callee,
            open_comments,
            args,
            inner_trailing_comments,
        } => {
            format_expr(callee, indent, out);
            format_call_args(open_comments, args, inner_trailing_comments, indent, out);
        }
        Expr::Object {
            entries,
            inner_trailing_comments,
        } => {
            if let Some(inline) = try_format_inline(expr, 0) {
                out.push_str(&inline);
                return;
            }
            if entries.is_empty() && inner_trailing_comments.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let child_indent = indent + INDENT_SPACES;
            for (i, entry) in entries.iter().enumerate() {
                if !entry.leading_comments.is_empty() {
                    push_comments(out, &entry.leading_comments, child_indent);
                }
                push_indent(out, child_indent);
                out.push_str(&entry.key);
                out.push_str(": ");
                format_expr(&entry.value, child_indent, out);
                if i + 1 < entries.len() {
                    out.push(',');
                }
                out.push('\n');
                if !entry.trailing_comments.is_empty() {
                    push_comments(out, &entry.trailing_comments, child_indent);
                }
            }
            if !inner_trailing_comments.is_empty() {
                push_comments(out, inner_trailing_comments, child_indent);
            }
            push_indent(out, indent);
            out.push('}');
        }
        Expr::Array {
            items,
            inner_trailing_comments,
        } => {
            if let Some(inline) = try_format_inline(expr, 0) {
                out.push_str(&inline);
                return;
            }
            if items.is_empty() && inner_trailing_comments.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            let child_indent = indent + INDENT_SPACES;
            for (i, item) in items.iter().enumerate() {
                if !item.leading_comments.is_empty() {
                    push_comments(out, &item.leading_comments, child_indent);
                }
                push_indent(out, child_indent);
                format_expr(&item.value, child_indent, out);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
                if !item.trailing_comments.is_empty() {
                    push_comments(out, &item.trailing_comments, child_indent);
                }
            }
            if !inner_trailing_comments.is_empty() {
                push_comments(out, inner_trailing_comments, child_indent);
            }
            push_indent(out, indent);
            out.push(']');
        }
    }
}

pub fn format_shell_statement(input: &str) -> Result<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }

    let (tokens, mut trailing_comments) = lex_shell(input)?;
    if tokens.is_empty() {
        let mut out = String::new();
        push_comments(&mut out, &trailing_comments, 0);
        return Ok(out.trim_end_matches('\n').to_string());
    }

    let top_leading_comments = tokens[0].leading_comments.clone();
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    let expr = parser.parse_expr()?;

    let mut has_trailing_semicolon = false;
    let mut semi_comments = Vec::new();
    while matches!(parser.peek_kind(), Some(TokenKind::Semicolon)) {
        has_trailing_semicolon = true;
        if let Some(semi_tok) = parser.next() {
            semi_comments.extend(semi_tok.leading_comments);
        }
    }
    if !semi_comments.is_empty() {
        semi_comments.extend(trailing_comments);
        trailing_comments = semi_comments;
    }
    if let Some(extra) = parser.peek() {
        bail!("第 {} 行末尾存在无法解析的多余符号: {:?}", extra.line, extra.kind);
    }

    let mut out = String::with_capacity(input.len() + 32);
    if !top_leading_comments.is_empty() {
        push_comments(&mut out, &top_leading_comments, 0);
    }
    format_expr(&expr, 0, &mut out);
    if has_trailing_semicolon {
        out.push(';');
    }
    if !trailing_comments.is_empty() {
        out.push('\n');
        push_comments(&mut out, &trailing_comments, 0);
        while out.ends_with('\n') {
            out.pop();
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mongo::shell::parse_shell_statement;

    #[test]
    fn keeps_default_find_compact() {
        let input = "db.getCollection('users').find({})";
        let formatted = format_shell_statement(input).unwrap();
        assert_eq!(formatted, input);
    }

    #[test]
    fn formats_chained_find_with_nested_objects_and_preserves_semantics() {
        let input = "db.getCollection('users').find({status:'active',age:{$gte:18,$lt:60}},{name:1,email:1}).sort({createdAt:-1}).skip(10).limit(25)";
        let formatted = format_shell_statement(input).unwrap();
        let expected = "\
db.getCollection('users')
  .find(
    {
      status: 'active',
      age: {
        $gte: 18,
        $lt: 60
      }
    },
    {
      name: 1,
      email: 1
    }
  )
  .sort({ createdAt: -1 })
  .skip(10)
  .limit(25)";
        assert_eq!(formatted, expected);

        assert_eq!(format_shell_statement(&formatted).unwrap(), formatted);

        assert_eq!(
            parse_shell_statement(input, "x").unwrap(),
            parse_shell_statement(&formatted, "x").unwrap()
        );
    }

    #[test]
    fn formats_aggregate_pipeline_cleanly() {
        let input = "db.getCollection('orders').aggregate([{$match:{status:'paid',amount:{$gt:100}}},{$group:{_id:'$userId',total:{$sum:'$amount'}}},{$sort:{total:-1}},{$limit:20}])";
        let formatted = format_shell_statement(input).unwrap();
        let expected = "\
db.getCollection('orders').aggregate([
  {
    $match: {
      status: 'paid',
      amount: { $gt: 100 }
    }
  },
  {
    $group: {
      _id: '$userId',
      total: { $sum: '$amount' }
    }
  },
  { $sort: { total: -1 } },
  { $limit: 20 }
])";
        assert_eq!(formatted, expected);
        assert_eq!(format_shell_statement(&formatted).unwrap(), formatted);
        assert_eq!(
            parse_shell_statement(input, "orders").unwrap(),
            parse_shell_statement(&formatted, "orders").unwrap()
        );
    }

    #[test]
    fn preserves_comments_regex_and_bson_constructors() {
        let input = r#"
            // 查询活跃用户
            db.users.find({
                _id: ObjectId('507f1f77bcf86cd799439011'),
                // 匹配姓名
                name: /^alice/i,
                createdAt: new Date("2026-01-01T00:00:00Z"),
                tags: { $in: ['a', 'b', 'c'] }
            })
        "#;
        let formatted = format_shell_statement(input).unwrap();
        assert!(formatted.contains("// 查询活跃用户"));
        assert!(formatted.contains("// 匹配姓名"));
        assert!(formatted.contains("ObjectId('507f1f77bcf86cd799439011')"));
        assert!(formatted.contains("/^alice/i"));
        assert!(formatted.contains("new Date(\"2026-01-01T00:00:00Z\")"));
        assert!(formatted.contains("tags: { $in: ['a', 'b', 'c'] }"));
        assert_eq!(
            parse_shell_statement(input, "users").unwrap(),
            parse_shell_statement(&formatted, "users").unwrap()
        );
    }

    #[test]
    fn rejects_unclosed_string_safely() {
        assert!(format_shell_statement("db.users.find({ name: 'unclosed })").is_err());
    }

    #[test]
    fn formats_chinese_collection_and_field_names_safely() {
        let input = "db.getCollection('订单').find({状态:'已支付','客户.姓名':'张三',标签:{$in:['核心','VIP']}})";
        let formatted = format_shell_statement(input).unwrap();
        assert!(formatted.contains("状态: '已支付'"));
        assert!(formatted.contains("'客户.姓名': '张三'"));
        assert!(formatted.contains("标签: { $in: ['核心', 'VIP'] }"));
        assert_eq!(format_shell_statement(&formatted).unwrap(), formatted);
        assert_eq!(
            parse_shell_statement(input, "订单").unwrap(),
            parse_shell_statement(&formatted, "订单").unwrap()
        );
    }

    #[test]
    fn preserves_comments_in_all_syntactic_positions_and_is_idempotent() {
        let input = r#"
            db[/* col comment */ 'users']
              // filter step
              .find(
                // filter arg
                {
                  status /* before colon */ : /* after colon */ 'active' /* before comma */,
                  createdAt: new /* ctor note */ Date("2026-01-01T00:00:00Z")
                },
                // projection arg
                { name: 1 }
                // end of find args
              )
              // sort step
              .sort({ createdAt: -1 })
              // before semicolon
              ;
        "#;

        let formatted = format_shell_statement(input).unwrap();
        for expected in [
            "/* col comment */",
            "// filter step",
            "// filter arg",
            "/* before colon */",
            "/* after colon */",
            "/* before comma */",
            "/* ctor note */",
            "// projection arg",
            "// end of find args",
            "// sort step",
            "// before semicolon",
        ] {
            assert!(
                formatted.contains(expected),
                "missing comment `{expected}` in formatted output:\n{formatted}"
            );
        }

        let formatted_again = format_shell_statement(&formatted).unwrap();
        assert_eq!(formatted_again, formatted);

        assert_eq!(
            parse_shell_statement(input, "fallback").unwrap(),
            parse_shell_statement(&formatted, "fallback").unwrap()
        );

        let agg = "db.orders.aggregate([{ $match: {} } /* stage1 */, { $limit: 5 }])";
        let agg_fmt = format_shell_statement(agg).unwrap();
        assert!(agg_fmt.contains("/* stage1 */"));
        assert_eq!(format_shell_statement(&agg_fmt).unwrap(), agg_fmt);
        assert_eq!(
            parse_shell_statement(agg, "orders").unwrap(),
            parse_shell_statement(&agg_fmt, "orders").unwrap()
        );
    }

    #[test]
    fn rejects_excessive_nesting_instead_of_stack_overflow() {
        let deep = format!("{}{{}}{}", "{a:".repeat(200), "}".repeat(200));
        let err = format_shell_statement(&deep).unwrap_err();
        assert!(
            err.to_string().contains("嵌套层级"),
            "expected nesting error, got: {err}"
        );

        let deep_new = format!("{}Date()", "new ".repeat(200));
        assert!(format_shell_statement(&deep_new).is_err());
    }

    #[test]
    fn formats_create_collection_cleanly() {
        let input = "db.createCollection('logs',{capped:true,size:1024})";
        let formatted = format_shell_statement(input).unwrap();
        assert!(formatted.contains("db.createCollection"));
        assert_eq!(
            parse_shell_statement(input, "fallback").unwrap(),
            parse_shell_statement(&formatted, "fallback").unwrap()
        );

        let cu = "db.createUser({user:'app',pwd:'secret',roles:[{role:'readWrite',db:'my_app'}]})";
        let cu_fmt = format_shell_statement(cu).unwrap();
        assert_eq!(
            parse_shell_statement(cu, "fallback").unwrap(),
            parse_shell_statement(&cu_fmt, "fallback").unwrap()
        );

        let gu_fmt = format_shell_statement("db.getUsers({showPrivileges:true})").unwrap();
        assert_eq!(
            parse_shell_statement("db.getUsers({showPrivileges:true})", "fallback").unwrap(),
            parse_shell_statement(&gu_fmt, "fallback").unwrap()
        );

        let du_fmt = format_shell_statement("db.dropUser('app')").unwrap();
        assert_eq!(
            parse_shell_statement("db.dropUser('app')", "fallback").unwrap(),
            parse_shell_statement(&du_fmt, "fallback").unwrap()
        );
    }
}

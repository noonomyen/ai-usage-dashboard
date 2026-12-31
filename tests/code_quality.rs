use std::fs;
use std::path::{Path, PathBuf};

fn collect_repo_text_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).expect("read directory");
    for entry in entries {
        let entry = entry.expect("read directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_repo_text_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext,
                    "rs" | "toml" | "md" | "json" | "svg" | "txt" | "yml" | "yaml"
                )
            })
        {
            out.push(path);
        }
    }
}

fn find_repo_char_violations(mut is_violation: impl FnMut(char) -> bool) -> Vec<String> {
    let sample_mutex_ok = audit_src_for_write_apis(
        "src/app/instance.rs",
        r#"
            use std::fs::{self, OpenOptions};
            use std::os::unix::net::UnixListener;
            fn ok() {
                let _ = OpenOptions::new().read(true).write(true).create(true);
                let _ = fs::remove_file("a.sock");
                let _ = UnixListener::bind("a.sock");
            }
        "#,
    );
    assert!(
        sample_mutex_ok.is_empty(),
        "Unexpected false positives for mutex module: {sample_mutex_ok:?}"
    );
    let sample_mutex_bad = audit_src_for_write_apis(
        "src/app/instance.rs",
        r#"
            fn bad() {
                let _ = std::process::Command::new("sh");
                let _ = keyring::Entry::new("s", "u").unwrap().set_password("x");
            }
        "#,
    );
    assert_eq!(sample_mutex_bad.len(), 2);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("Cargo.toml")];
    for extra in ["README.md", "LICENSE"] {
        let path = root.join(extra);
        if path.is_file() {
            files.push(path);
        }
    }
    for sub in ["src", "tests", "assets", "docs", ".github"] {
        let sub_dir = root.join(sub);
        if sub_dir.is_dir() {
            collect_repo_text_files(&sub_dir, &mut files);
        }
    }
    files.sort();
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("read UTF-8 source file");
        let rel = path.strip_prefix(root).unwrap_or(&path);
        for (line_idx, line) in text.lines().enumerate() {
            for (col_idx, ch) in line.chars().enumerate() {
                if is_violation(ch) {
                    violations.push(format!(
                        "{}:{}:{}: U+{:04X}",
                        rel.display(),
                        line_idx + 1,
                        col_idx + 1,
                        ch as u32
                    ));
                }
            }
        }
    }
    violations
}

#[test]
fn codebase_has_no_emdash_or_endash() {
    let violations = find_repo_char_violations(|ch| matches!(ch, '\u{2014}' | '\u{2013}'));
    assert!(
        violations.is_empty(),
        "Disallowed emdash/endash characters found:\n{}",
        violations.join("\n")
    );
}

#[test]
fn codebase_is_pure_ascii_english_only() {
    let violations = find_repo_char_violations(|ch| {
        !ch.is_ascii() || (ch.is_ascii_control() && !matches!(ch, '\n' | '\r' | '\t'))
    });
    assert!(
        violations.is_empty(),
        "Non-ASCII / disallowed control characters found:\n{}",
        violations.join("\n")
    );
}

#[derive(Debug, PartialEq, Eq)]
enum RustCommentKind {
    Line(String),
    Block,
}

#[derive(Debug, PartialEq, Eq)]
struct FoundComment {
    line: usize,
    col: usize,
    kind: RustCommentKind,
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn extract_rust_comments(src: &str) -> Vec<FoundComment> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut line_start = 0usize;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            line_start = i;
            continue;
        }

        if b == b'r' {
            let valid_raw_prefix = i == 0
                || !is_ident_byte(bytes[i - 1])
                || ((bytes[i - 1] == b'b' || bytes[i - 1] == b'c')
                    && (i < 2 || !is_ident_byte(bytes[i - 2])));
            if valid_raw_prefix {
                let mut hashes = 0usize;
                while i + 1 + hashes < len && bytes[i + 1 + hashes] == b'#' {
                    hashes += 1;
                }
                if i + 1 + hashes < len && bytes[i + 1 + hashes] == b'"' {
                    i += 1 + hashes + 1;
                    while i < len {
                        if bytes[i] == b'\n' {
                            line += 1;
                            i += 1;
                            line_start = i;
                            continue;
                        }
                        if bytes[i] == b'"'
                            && bytes
                                .get(i + 1..i + 1 + hashes)
                                .is_some_and(|s| s.iter().all(|c| *c == b'#'))
                        {
                            i += 1 + hashes;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
            }
        }

        if b == b'"' {
            i += 1;
            while i < len {
                match bytes[i] {
                    b'\\' => {
                        i += 1;
                        if i < len {
                            if bytes[i] == b'\n' {
                                line += 1;
                                line_start = i + 1;
                            }
                            i += 1;
                        }
                    }
                    b'"' => {
                        i += 1;
                        break;
                    }
                    b'\n' => {
                        line += 1;
                        i += 1;
                        line_start = i;
                    }
                    _ => i += 1,
                }
            }
            continue;
        }

        if b == b'\'' {
            if i + 1 < len && bytes[i + 1] == b'\\' {
                let mut j = i + 2;
                if j < len {
                    j += 1;
                }
                while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
                    j += 1;
                }
                if j < len && bytes[j] == b'\'' {
                    i = j + 1;
                    continue;
                }
            } else if i + 1 < len
                && bytes[i + 1] != b'\''
                && bytes[i + 1] != b'\n'
                && let Some(ch) = src[i + 1..].chars().next()
            {
                let next_quote = i + 1 + ch.len_utf8();
                if next_quote < len && bytes[next_quote] == b'\'' {
                    i = next_quote + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let col = src[line_start..i].chars().count() + 1;
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            let raw_comment = src[start..i].trim_end_matches('\r').to_string();
            out.push(FoundComment {
                line,
                col,
                kind: RustCommentKind::Line(raw_comment),
            });
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let col = src[line_start..i].chars().count() + 1;
            let comment_line = line;
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                    line_start = i;
                } else if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(FoundComment {
                line: comment_line,
                col,
                kind: RustCommentKind::Block,
            });
            continue;
        }

        i += 1;
    }

    out
}

enum CommentPolicyVerdict {
    Warning(String),
    Error(String),
}

fn evaluate_comment(rel: &str, found: &FoundComment) -> CommentPolicyVerdict {
    match &found.kind {
        RustCommentKind::Block => CommentPolicyVerdict::Error(format!(
            "{}:{}:{}: block comment is disallowed",
            rel, found.line, found.col
        )),
        RustCommentKind::Line(text) => {
            if !text.starts_with("///")
                && !text.starts_with("//!")
                && let Some(after_slashes) = text.strip_prefix("// ")
                && let Some(desc) = after_slashes
                    .strip_prefix("TODO: ")
                    .or_else(|| after_slashes.strip_prefix("FIX: "))
                && !desc.trim().is_empty()
            {
                CommentPolicyVerdict::Warning(format!(
                    "WARNING: {rel}:{}:{}: pending comment '{text}'",
                    found.line, found.col
                ))
            } else {
                CommentPolicyVerdict::Error(format!(
                    "{}:{}:{}: disallowed comment '{text}' (only '// TODO: <msg>' or '// FIX: <msg>' is permitted)",
                    rel, found.line, found.col
                ))
            }
        }
    }
}

fn audit_rust_source_comments(rel: &str, src: &str) -> (Vec<String>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    for comment in extract_rust_comments(src) {
        match evaluate_comment(rel, &comment) {
            CommentPolicyVerdict::Warning(w) => warnings.push(w),
            CommentPolicyVerdict::Error(e) => errors.push(e),
        }
    }
    (warnings, errors)
}

#[test]
fn codebase_has_no_unapproved_comments() {
    let (sample_warnings, sample_errors) = audit_rust_source_comments(
        "sample.rs",
        r###"
            let url = "https://example.com/path";
            let raw = r#"// not a comment"#;
            let raw2 = r##"/* also not a comment */"##;
            let ch = '"';
            // TODO: replace placeholder endpoint
            // FIX: tighten timeout check
            // logic comment
            // TODO:missing_space
            // TODO:
            // todo: lowercase tag
            /// doc comment
            /* block comment */
        "###,
    );
    assert_eq!(sample_warnings.len(), 2);
    assert_eq!(sample_errors.len(), 6);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for sub in ["src", "tests"] {
        let sub_dir = root.join(sub);
        if sub_dir.is_dir() {
            collect_repo_text_files(&sub_dir, &mut files);
        }
    }
    files.retain(|p| p.extension().and_then(|e| e.to_str()) == Some("rs"));
    files.sort();
    assert!(!files.is_empty());

    let mut all_errors = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("read Rust source file");
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel_str = rel.display().to_string();
        let (warnings, errors) = audit_rust_source_comments(&rel_str, &text);
        for w in warnings {
            eprintln!("{w}");
        }
        all_errors.extend(errors);
    }

    assert!(
        all_errors.is_empty(),
        "Disallowed comments found:\n{}",
        all_errors.join("\n")
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LexToken {
    line: usize,
    text: String,
}

fn tokenize_rust_code_excluding_literals_and_comments(source: &str) -> Vec<LexToken> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut block_depth = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }

        if block_depth > 0 {
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                block_depth += 1;
                i += 2;
            } else if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            block_depth = 1;
            i += 2;
            continue;
        }

        if let Some(raw_hashes) = match_raw_string_prefix(bytes, i) {
            let prefix_len = if bytes[i] == b'b' || bytes[i] == b'c' {
                2 + raw_hashes + 1
            } else {
                1 + raw_hashes + 1
            };
            i += prefix_len;
            while i < len {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'"' {
                    let mut closed = true;
                    for h in 0..raw_hashes {
                        if bytes.get(i + 1 + h) != Some(&b'#') {
                            closed = false;
                            break;
                        }
                    }
                    if closed {
                        i += 1 + raw_hashes;
                        break;
                    }
                }
                i += 1;
            }
            continue;
        }

        if b == b'"'
            || ((b == b'b' || b == b'c')
                && bytes.get(i + 1) == Some(&b'"')
                && (i == 0 || !is_ident_byte(bytes[i - 1])))
        {
            i += if b == b'"' { 1 } else { 2 };
            while i < len {
                if bytes[i] == b'\\' {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        line += 1;
                    }
                    i = (i + 2).min(len);
                    continue;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        if b == b'\''
            && let Some(char_lit_end) = match_char_literal_end(bytes, i)
        {
            i = char_lit_end;
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if let Ok(ident) = std::str::from_utf8(&bytes[start..i]) {
                tokens.push(LexToken {
                    line,
                    text: ident.to_string(),
                });
            }
            continue;
        }

        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            tokens.push(LexToken {
                line,
                text: "::".to_string(),
            });
            i += 2;
            continue;
        }

        if matches!(b, b'.' | b'(' | b')' | b'{' | b'}' | b';' | b'*')
            && let Ok(sym) = std::str::from_utf8(&bytes[i..=i])
        {
            tokens.push(LexToken {
                line,
                text: sym.to_string(),
            });
        }

        i += 1;
    }

    tokens
}

fn match_raw_string_prefix(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    let start = if bytes.get(i) == Some(&b'r') {
        i + 1
    } else if matches!(bytes.get(i), Some(b'b' | b'c')) && bytes.get(i + 1) == Some(&b'r') {
        i + 2
    } else {
        return None;
    };
    let mut k = start;
    while bytes.get(k) == Some(&b'#') {
        k += 1;
    }
    if bytes.get(k) == Some(&b'"') {
        Some(k - start)
    } else {
        None
    }
}

fn match_char_literal_end(bytes: &[u8], i: usize) -> Option<usize> {
    let after = i + 1;
    let b1 = *bytes.get(after)?;
    if b1 == b'\\' {
        let mut cur = after + 1;
        while cur < bytes.len() && bytes[cur] != b'\n' {
            if bytes[cur] == b'\'' {
                return Some(cur + 1);
            }
            if bytes[cur] == b'\\' {
                cur += 2;
                continue;
            }
            cur += 1;
        }
        None
    } else if b1 != b'\'' && b1 != b'\n' && bytes.get(after + 1) == Some(&b'\'') {
        Some(after + 2)
    } else {
        None
    }
}

fn audit_src_for_write_apis(rel_path: &str, source: &str) -> Vec<String> {
    const FORBIDDEN_SINGLE_IDENTS: &[&str] = &[
        "OpenOptions",
        "OpenOptionsExt",
        "DirBuilder",
        "create_dir",
        "create_dir_all",
        "create_new",
        "remove_file",
        "remove_dir",
        "remove_dir_all",
        "hard_link",
        "soft_link",
        "symlink",
        "set_permissions",
        "set_len",
        "set_modified",
        "set_times",
        "sync_all",
        "sync_data",
        "chown",
        "fchown",
        "lchown",
        "set_password",
        "set_secret",
        "delete_password",
        "delete_credential",
    ];
    const FORBIDDEN_FS_IMPORTS: &[&str] = &[
        "write",
        "rename",
        "copy",
        "remove_file",
        "remove_dir",
        "remove_dir_all",
        "create_dir",
        "create_dir_all",
        "hard_link",
        "soft_link",
        "set_permissions",
    ];

    let is_mutex_module = rel_path == "src/app/instance.rs";
    let tokens = tokenize_rust_code_excluding_literals_and_comments(source);
    let mut errors = Vec::new();
    let mut in_use = false;

    for (idx, tok) in tokens.iter().enumerate() {
        if tok.text == "use" {
            in_use = true;
        } else if tok.text == ";" {
            in_use = false;
        }

        if in_use
            && matches!(
                tok.text.as_str(),
                "fs" | "File" | "Command" | "OpenOptions" | "UnixListener" | "UnixDatagram"
            )
            && tokens.get(idx + 1).map(|t| t.text.as_str()) == Some("as")
        {
            errors.push(format!(
                "{}:{}: forbidden alias of restricted API '{}'",
                rel_path, tok.line, tok.text
            ));
        }

        if matches!(
            tok.text.as_str(),
            "set_password" | "set_secret" | "delete_password" | "delete_credential"
        ) || (!is_mutex_module && FORBIDDEN_SINGLE_IDENTS.contains(&tok.text.as_str()))
        {
            errors.push(format!(
                "{}:{}: forbidden filesystem/vault mutation symbol '{}'",
                rel_path, tok.line, tok.text
            ));
        }

        if tok.text == "Command"
            && tokens.get(idx + 1).map(|t| t.text.as_str()) == Some("::")
            && tokens.get(idx + 2).map(|t| t.text.as_str()) == Some("new")
            && !rel_path.starts_with("src/providers/")
        {
            errors.push(format!(
                "{}:{}: Command::new is only allowed in src/providers/",
                rel_path, tok.line
            ));
        }

        if !is_mutex_module
            && matches!(
                (
                    tok.text.as_str(),
                    tokens.get(idx + 1).map(|t| t.text.as_str()),
                    tokens.get(idx + 2).map(|t| t.text.as_str()),
                ),
                ("fs", Some("::"), Some("write" | "copy" | "rename" | "*"))
                    | (
                        "File",
                        Some("::"),
                        Some("create" | "create_new" | "create_buffered" | "options")
                    )
                    | ("UnixListener", Some("::"), Some("bind"))
                    | ("UnixDatagram", Some("::"), Some("bind"))
            )
        {
            let member = tokens
                .get(idx + 2)
                .map(|t| t.text.as_str())
                .unwrap_or("unknown");
            errors.push(format!(
                "{}:{}: forbidden write/bind call '{}::{}'",
                rel_path, tok.line, tok.text, member
            ));
        }

        if !is_mutex_module
            && tok.text == "fs"
            && tokens.get(idx + 1).map(|t| t.text.as_str()) == Some("::")
            && tokens.get(idx + 2).map(|t| t.text.as_str()) == Some("{")
        {
            let mut j = idx + 3;
            let mut brace_depth = 1usize;
            while let Some(inner) = tokens.get(j) {
                if inner.text == "{" {
                    brace_depth += 1;
                } else if inner.text == "}" {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        break;
                    }
                } else if inner.text == "*"
                    || FORBIDDEN_FS_IMPORTS.contains(&inner.text.as_str())
                    || (inner.text == "self"
                        && tokens.get(j + 1).map(|t| t.text.as_str()) == Some("as"))
                {
                    errors.push(format!(
                        "{}:{}: forbidden std::fs import '{}'",
                        rel_path, inner.line, inner.text
                    ));
                }
                j += 1;
            }
        }
    }

    errors
}

#[test]
fn src_contains_no_file_or_vault_write_apis() {
    let sample_bad = audit_src_for_write_apis(
        "sample.rs",
        r#"
            use std::fs::{self, File, OpenOptions, write};
            fn bad() {
                let _ = fs::write("a", b"b");
                let _ = fs::rename("a", "b");
                let _ = File::create("x");
                let _ = OpenOptions::new();
                let _ = std::os::unix::net::UnixListener::bind("/tmp/x.sock");
                let _ = keyring::Entry::new("s", "u").unwrap().set_password("x");
            }
        "#,
    );
    assert!(sample_bad.len() >= 6);

    let sample_good = audit_src_for_write_apis(
        "good.rs",
        r#"
            use std::fs::{self, File};
            use std::os::unix::net::UnixListener;
            fn ok() {
                let _ = fs::read_to_string("a");
                let _ = fs::symlink_metadata("a");
                let _ = File::open("a");
                let _ = UnixListener::bind_addr(&addr);
                let _ = "fs::write File::create set_password";
            }
        "#,
    );
    assert!(
        sample_good.is_empty(),
        "Unexpected false positives: {sample_good:?}"
    );

    let sample_mutex_ok = audit_src_for_write_apis(
        "src/app/instance.rs",
        r#"
            use std::fs::{self, OpenOptions};
            use std::os::unix::net::UnixListener;
            fn ok() {
                let _ = OpenOptions::new().read(true).write(true).create(true);
                let _ = fs::remove_file("a.sock");
                let _ = UnixListener::bind("a.sock");
            }
        "#,
    );
    assert!(
        sample_mutex_ok.is_empty(),
        "Unexpected false positives for mutex module: {sample_mutex_ok:?}"
    );
    let sample_mutex_bad = audit_src_for_write_apis(
        "src/app/instance.rs",
        r#"
            fn bad() {
                let _ = std::process::Command::new("sh");
                let _ = keyring::Entry::new("s", "u").unwrap().set_password("x");
            }
        "#,
    );
    assert_eq!(sample_mutex_bad.len(), 2);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut src_files = Vec::new();
    collect_repo_text_files(&root.join("src"), &mut src_files);
    src_files.retain(|p| p.extension().and_then(|e| e.to_str()) == Some("rs"));
    src_files.sort();
    assert!(!src_files.is_empty());

    let mut violations = Vec::new();
    for path in src_files {
        let text = fs::read_to_string(&path).expect("read src file");
        let rel = path.strip_prefix(root).unwrap_or(&path);
        violations.extend(audit_src_for_write_apis(&rel.display().to_string(), &text));
    }
    assert!(
        violations.is_empty(),
        "Forbidden file/vault write APIs found in src/:\n{}",
        violations.join("\n")
    );
}

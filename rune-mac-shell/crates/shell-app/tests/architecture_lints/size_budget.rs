//! Source size budget gate (`openspec/specs/workspace-structure/spec.md`).
//!
//! Limits use raw line counts; production lines exclude inline `#[cfg(test)] mod … { … }` blocks.
//! - production file <= 1,000 lines (`shell-win32/src/tray/core*.rs` exempt)
//! - module root (`mod.rs`, or `foo.rs` whose `foo/` holds production modules) <= 200 lines and
//!   without `fn` bodies or `impl` blocks (crate roots `lib.rs` / `main.rs` are plain files)
//! - inline test modules <= 200 lines per file
//! - test file <= 1,500 lines
//! - no numbered (`part_1.rs`) or meaningless (`misc.rs`) file names
//! - `#[allow(clippy::too_many_lines)]` count per crate may only shrink; file-level allows only in
//!   `tray/core*.rs`
//!
//! Legacy violations live in `size_baseline.txt` next to this file and may only shrink. After
//! shrinking a legacy item, tighten the baseline (never loosens it):
//! `$env:UPDATE_SIZE_BASELINE='1'; cargo gc test -p shell-app --test architecture_lints size_budget`

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const PROD_FILE_MAX: usize = 1_000;
const MODULE_ROOT_MAX: usize = 200;
const INLINE_TEST_MAX: usize = 200;
const TEST_FILE_MAX: usize = 1_500;
const UPDATE_ENV: &str = "UPDATE_SIZE_BASELINE";
const BOOTSTRAP_ENV: &str = "BOOTSTRAP_SIZE_BASELINE";
const CORE_DIR: &str = "crates/shell-win32/src/tray/";
/// The frozen tray core is byte-for-byte pinned, so its exemption sits on `mod core;` here.
const CORE_MOD_RS: &str = "crates/shell-win32/src/tray/mod.rs";
const NUMBERED_PREFIXES: [&str; 4] = ["part", "chunk", "section", "split"];
const MEANINGLESS_STEMS: [&str; 6] = ["misc", "other", "others", "stuff", "temp", "tmp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Src,
    InlineTest,
    Test,
    Name,
    LongFnAllows,
}

impl Kind {
    const ALL: [Kind; 5] = [
        Kind::Src,
        Kind::InlineTest,
        Kind::Test,
        Kind::Name,
        Kind::LongFnAllows,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Kind::Src => "src",
            Kind::InlineTest => "inline-test",
            Kind::Test => "test",
            Kind::Name => "name",
            Kind::LongFnAllows => "long-fn-allows",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// `(kind, normalized path or crate name)`; `foo/mod.rs` and `foo.rs` share one key.
type Key = (Kind, String);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    value: usize,
    /// Display path (actual file path relative to the workspace) or crate name.
    path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Violation {
    entry: Entry,
    limit: usize,
    what: &'static str,
}

#[derive(Debug, Default)]
struct Measurement {
    violations: BTreeMap<Key, Violation>,
    /// Violations that can never be baselined (file-level allow outside `tray/core*.rs`).
    hard_failures: Vec<String>,
}

#[derive(Debug)]
struct Outcome {
    failures: Vec<String>,
    /// Baseline after every permitted tightening (lower values, removed entries); never looser.
    tightened: BTreeMap<Key, Entry>,
    changed: bool,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root above crates/shell-app")
        .to_path_buf()
}

fn baseline_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/architecture_lints/size_baseline.txt")
}

fn module_key(rel: &str) -> String {
    rel.strip_suffix("/mod.rs")
        .map(|stem| format!("{stem}.rs"))
        .unwrap_or_else(|| rel.to_string())
}

fn rel_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if !path.file_name().is_some_and(|n| n == "target") {
                collect_rs(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `true` for `src/**/tests.rs` and anything under a `tests` directory inside `src`.
fn is_src_test_file(src_dir: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(src_dir).unwrap_or(path);
    path.file_name().is_some_and(|n| n == "tests.rs")
        || rel
            .parent()
            .is_some_and(|p| p.components().any(|c| c.as_os_str() == "tests"))
}

fn has_production_children(dir: &Path, src_dir: &Path, except: &Path) -> bool {
    let mut files = Vec::new();
    collect_rs(dir, &mut files);
    files
        .iter()
        .any(|f| f != except && !is_src_test_file(src_dir, f))
}

/// Module root: `dir/mod.rs` with production siblings, or `foo.rs` whose `foo/` holds production
/// modules. Crate roots (`src/lib.rs`, `src/main.rs`) are never module roots.
fn is_module_root(src_dir: &Path, path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let parent = path.parent().unwrap_or(src_dir);
    if parent == src_dir && (name == "lib.rs" || name == "main.rs") {
        return false;
    }
    if name == "mod.rs" {
        return has_production_children(parent, src_dir, path);
    }
    let dir = path.with_extension("");
    dir.is_dir() && has_production_children(&dir, src_dir, path)
}

fn is_tray_core(rel: &str) -> bool {
    rel.strip_prefix(CORE_DIR)
        .is_some_and(|rest| rest.starts_with("core") && !rest.contains('/'))
}

fn bad_name_reason(path: &Path) -> Option<&'static str> {
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    if MEANINGLESS_STEMS.contains(&stem.as_str()) {
        return Some("meaningless file name");
    }
    NUMBERED_PREFIXES.iter().find_map(|prefix| {
        let rest = stem.strip_prefix(prefix)?;
        let digits = rest.strip_prefix('_').unwrap_or(rest);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then_some("numbered file name")
    })
}

// ---------------------------------------------------------------------------
// Lexing helpers
// ---------------------------------------------------------------------------

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Returns the byte index of the `}` matching the `{` at `open`, skipping comments, string, raw
/// string, and char literals.
fn matching_brace(text: &str, open: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut nest = 0usize;
                while i < b.len() {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        nest += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        nest -= 1;
                        i += 2;
                        if nest == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            b'"' => {
                i = skip_string(b, i);
                continue;
            }
            b'\'' => {
                if b.get(i + 1) == Some(&b'\\') {
                    i += 2;
                    while i < b.len() && b[i] != b'\'' {
                        i += 1;
                    }
                } else if b.get(i + 2) == Some(&b'\'') {
                    i += 2;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Skips the string literal whose opening quote is at `quote`, returning the index after it.
fn skip_string(b: &[u8], quote: usize) -> usize {
    let mut hashes = 0usize;
    while quote > hashes && b[quote - 1 - hashes] == b'#' {
        hashes += 1;
    }
    let r = quote.checked_sub(hashes + 1);
    let is_raw = r.is_some_and(|r| {
        b[r] == b'r'
            && (r == 0
                || !is_ident_byte(b[r - 1])
                || (b[r - 1] == b'b' && (r == 1 || !is_ident_byte(b[r - 2]))))
    });
    let mut i = quote + 1;
    if is_raw {
        while i < b.len() {
            if b[i] == b'"' && b[i + 1..].iter().take(hashes).filter(|&&c| c == b'#').count() == hashes
            {
                return i + 1 + hashes;
            }
            i += 1;
        }
        return b.len();
    }
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

fn line_of(starts: &[usize], byte: usize) -> usize {
    match starts.binary_search(&byte) {
        Ok(i) => i,
        Err(i) => i - 1,
    }
}

fn strip_visibility(t: &str) -> &str {
    if let Some(rest) = t.strip_prefix("pub(") {
        return rest.split_once(')').map_or(t, |(_, r)| r.trim_start());
    }
    t.strip_prefix("pub ").unwrap_or(t)
}

/// 0-based inclusive line ranges of inline `#[cfg(test)] mod name { … }` blocks.
fn inline_test_blocks(text: &str) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let starts = line_starts(text);
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if t == "#[cfg(test)]" || t.starts_with("#[cfg(all(test") {
            let mut j = i + 1;
            while j < lines.len() {
                let u = lines[j].trim();
                if u.is_empty() || u.starts_with("#[") || u.starts_with("//") {
                    j += 1;
                } else {
                    break;
                }
            }
            let opens_block = lines.get(j).is_some_and(|l| {
                strip_visibility(l.trim())
                    .strip_prefix("mod ")
                    .is_some_and(|rest| rest.contains('{'))
            });
            if opens_block {
                let open = starts[j] + lines[j].find('{').unwrap_or_default();
                if let Some(close) = matching_brace(text, open) {
                    let end = line_of(&starts, close);
                    blocks.push((i, end));
                    i = end + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    blocks
}

/// `true` when the trimmed line starts a `fn` item (after visibility and qualifiers).
fn starts_fn_item(t: &str) -> bool {
    let mut rest = strip_visibility(t);
    loop {
        let Some((head, tail)) = rest.split_once(char::is_whitespace) else {
            return false;
        };
        match head {
            "fn" => return true,
            "const" | "async" | "unsafe" | "extern" | "default" | "\"C\"" | "\"system\"" => {
                rest = tail.trim_start();
            }
            _ => return false,
        }
    }
}

/// `true` when the `fn` item starting at `lines[start]` has a body (`{` before `;`).
fn fn_has_body(lines: &[&str], start: usize) -> bool {
    let mut depth = 0i32;
    for line in &lines[start..] {
        for c in line.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                '{' if depth == 0 => return true,
                ';' if depth == 0 => return false,
                _ => {}
            }
        }
    }
    false
}

fn has_fn_body_or_impl(prod_lines: &[&str]) -> bool {
    prod_lines.iter().enumerate().any(|(i, line)| {
        let t = line.trim();
        if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
            return false;
        }
        t.starts_with("impl ")
            || t.starts_with("impl<")
            || t.starts_with("unsafe impl")
            || (starts_fn_item(t) && fn_has_body(prod_lines, i))
    })
}

// ---------------------------------------------------------------------------
// Measurement
// ---------------------------------------------------------------------------

fn record(m: &mut Measurement, kind: Kind, path: &str, value: usize, limit: usize, what: &'static str) {
    let key = (kind, module_key(path));
    let entry = Entry {
        value,
        path: path.to_string(),
    };
    m.violations.insert(key, Violation { entry, limit, what });
}

fn measure_production_file(
    m: &mut Measurement,
    allows: &mut usize,
    src_dir: &Path,
    path: &Path,
    rel: &str,
) {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {rel}: {e}"));
    let lines: Vec<&str> = text.lines().collect();
    let blocks = inline_test_blocks(&text);
    let in_tests = |i: usize| blocks.iter().any(|&(s, e)| (s..=e).contains(&i));
    let prod_lines: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|&(i, _)| !in_tests(i))
        .map(|(_, l)| *l)
        .collect();
    let test_lines = lines.len() - prod_lines.len();
    let core = is_tray_core(rel);

    if is_module_root(src_dir, path) {
        let logic = has_fn_body_or_impl(&prod_lines);
        if prod_lines.len() > MODULE_ROOT_MAX || logic {
            let what = if logic { "module root with fn/impl" } else { "module root" };
            record(m, Kind::Src, rel, prod_lines.len(), MODULE_ROOT_MAX, what);
        }
    } else if !core && prod_lines.len() > PROD_FILE_MAX {
        record(m, Kind::Src, rel, prod_lines.len(), PROD_FILE_MAX, "production file");
    }
    if test_lines > INLINE_TEST_MAX {
        record(m, Kind::InlineTest, rel, test_lines, INLINE_TEST_MAX, "inline test module");
    }

    for (i, line) in prod_lines.iter().enumerate() {
        let t = line.trim();
        let is_allow = (t.starts_with("#[") || t.starts_with("#!["))
            && t.contains("clippy::too_many_lines")
            && (t.contains("allow(") || t.contains("expect("));
        if !is_allow || core {
            continue;
        }
        let target = prod_lines[i + 1..]
            .iter()
            .map(|l| strip_visibility(l.trim()))
            .find(|l| !l.is_empty() && !l.starts_with("#[") && !l.starts_with("//"))
            .unwrap_or_default();
        let whole_module = t.starts_with("#![") || target.starts_with("mod ");
        if whole_module && rel == CORE_MOD_RS && target.starts_with("mod core") {
            continue;
        }
        if whole_module || target.starts_with("impl") || target.starts_with("unsafe impl") {
            m.hard_failures.push(format!(
                "{rel}:{}: `allow(clippy::too_many_lines)` must sit on each fn; module-wide or \
                 impl-wide allows are only allowed for tray/core*.rs",
                i + 1
            ));
        } else {
            *allows += 1;
        }
    }
}

fn measure(root: &Path) -> Measurement {
    let mut m = Measurement::default();
    let mut crates: Vec<PathBuf> = fs::read_dir(root.join("crates"))
        .expect("crates dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("Cargo.toml").is_file())
        .collect();
    crates.sort();

    for crate_dir in crates {
        let crate_name = crate_dir.file_name().unwrap().to_string_lossy().into_owned();
        let src_dir = crate_dir.join("src");
        let mut src_files = Vec::new();
        collect_rs(&src_dir, &mut src_files);
        let mut test_files = Vec::new();
        collect_rs(&crate_dir.join("tests"), &mut test_files);

        let mut allows = 0usize;
        for path in &src_files {
            let rel = rel_path(root, path);
            if is_src_test_file(&src_dir, path) {
                test_files.push(path.clone());
            } else {
                measure_production_file(&mut m, &mut allows, &src_dir, path, &rel);
            }
        }
        for path in &test_files {
            let rel = rel_path(root, path);
            let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {rel}: {e}"));
            let n = text.lines().count();
            if n > TEST_FILE_MAX {
                record(&mut m, Kind::Test, &rel, n, TEST_FILE_MAX, "test file");
            }
        }
        for path in src_files.iter().chain(&test_files) {
            if let Some(what) = bad_name_reason(path) {
                record(&mut m, Kind::Name, &rel_path(root, path), 0, 0, what);
            }
        }
        if allows > 0 {
            record(&mut m, Kind::LongFnAllows, &crate_name, allows, 0, "allow(clippy::too_many_lines)");
        }
    }
    m
}

// ---------------------------------------------------------------------------
// Baseline ratchet
// ---------------------------------------------------------------------------

fn parse_baseline(text: &str) -> Result<BTreeMap<Key, Entry>, String> {
    let mut out = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = t.split_whitespace().collect();
        let [kind, value, path] = parts[..] else {
            return Err(format!("line {}: expected `<kind> <value> <path>`: {t}", n + 1));
        };
        let kind = Kind::parse(kind).ok_or_else(|| format!("line {}: unknown kind `{kind}`", n + 1))?;
        let value = value
            .parse()
            .map_err(|_| format!("line {}: bad value `{value}`", n + 1))?;
        let entry = Entry {
            value,
            path: path.to_string(),
        };
        if out.insert((kind, module_key(path)), entry).is_some() {
            return Err(format!("line {}: duplicate entry {path}", n + 1));
        }
    }
    Ok(out)
}

fn render_baseline(entries: &BTreeMap<Key, Entry>) -> String {
    let mut out = String::from(
        "# Source size budget baseline: openspec/specs/workspace-structure/spec.md\n\
         # Entries may only be removed or lowered. After shrinking a legacy item, tighten with:\n\
         #   $env:UPDATE_SIZE_BASELINE='1'; cargo gc test -p shell-app --test architecture_lints size_budget\n\
         # Format: <kind> <value> <path-or-crate>\n",
    );
    for ((kind, _), entry) in entries {
        out.push_str(&format!("{} {} {}\n", kind.as_str(), entry.value, entry.path));
    }
    out
}

fn evaluate(baseline: &BTreeMap<Key, Entry>, m: &Measurement) -> Outcome {
    let mut failures = m.hard_failures.clone();
    let mut tightened = BTreeMap::new();
    for (key, v) in &m.violations {
        let (kind, path) = (key.0.as_str(), &v.entry.path);
        match baseline.get(key) {
            None => failures.push(format!(
                "{path}: {} {} exceeds limit {} ({kind}); split by responsibility",
                v.what, v.entry.value, v.limit
            )),
            Some(rec) if v.entry.value > rec.value => {
                failures.push(format!(
                    "{path}: {kind} grew to {} (baseline {}); move code into a new module first",
                    v.entry.value, rec.value
                ));
                tightened.insert(key.clone(), rec.clone());
            }
            Some(rec) => {
                if v.entry.value < rec.value {
                    failures.push(format!(
                        "{path}: {kind} shrank to {} (baseline {}); tighten the baseline",
                        v.entry.value, rec.value
                    ));
                }
                tightened.insert(key.clone(), v.entry.clone());
            }
        }
    }
    for (key, rec) in baseline {
        if !m.violations.contains_key(key) {
            failures.push(format!(
                "{}: {} is within limits now or gone; remove its baseline entry",
                rec.path,
                key.0.as_str()
            ));
        }
    }
    let changed = &tightened != baseline;
    Outcome {
        failures,
        tightened,
        changed,
    }
}

#[test]
fn size_budget_holds_against_baseline() {
    let m = measure(&workspace_root());
    let path = baseline_path();
    if std::env::var_os(BOOTSTRAP_ENV).is_some() && !path.exists() {
        let all: BTreeMap<Key, Entry> = m
            .violations
            .iter()
            .map(|(k, v)| (k.clone(), v.entry.clone()))
            .collect();
        fs::write(&path, render_baseline(&all)).expect("write baseline");
    }
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let baseline = parse_baseline(&text).unwrap_or_else(|e| panic!("size_baseline.txt {e}"));
    let mut outcome = evaluate(&baseline, &m);
    if std::env::var_os(UPDATE_ENV).is_some() && outcome.changed {
        fs::write(&path, render_baseline(&outcome.tightened)).expect("write baseline");
        outcome = evaluate(&outcome.tightened, &m);
    }
    assert!(
        outcome.failures.is_empty(),
        "size budget violations ({}):\n{}",
        outcome.failures.len(),
        outcome.failures.join("\n")
    );
}

// ---------------------------------------------------------------------------
// Self-tests on synthetic trees
// ---------------------------------------------------------------------------

struct TempTree(PathBuf);

impl TempTree {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("size-budget-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp tree");
        Self(dir)
    }

    fn file(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).expect("parent dir");
        fs::write(path, text).expect("write file");
    }

    fn crate_dir(&self, name: &str) {
        self.file(&format!("crates/{name}/Cargo.toml"), "[package]\n");
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lines(n: usize) -> String {
    "// line\n".repeat(n)
}

fn keys_of(m: &Measurement) -> Vec<String> {
    m.violations
        .iter()
        .map(|((k, _), v)| format!("{} {} {}", k.as_str(), v.entry.value, v.entry.path))
        .collect()
}

#[test]
fn size_budget_measures_each_limit_kind() {
    let t = TempTree::new("kinds");
    t.crate_dir("demo");
    t.file("crates/demo/src/lib.rs", "mod a;\n");
    t.file("crates/demo/src/big.rs", &lines(1_001));
    t.file("crates/demo/src/fits.rs", &lines(1_000));
    let tests_body = format!("#[cfg(test)]\nmod tests {{\n{}}}\n", lines(199));
    t.file("crates/demo/src/inline.rs", &format!("{}{tests_body}", lines(10)));
    t.file("crates/demo/src/root.rs", "mod child;\npub fn logic() {}\n");
    t.file("crates/demo/src/root/child.rs", "pub struct S;\n");
    t.file("crates/demo/src/thin.rs", "mod a;\n");
    t.file("crates/demo/src/thin/tests.rs", &lines(5));
    t.file("crates/demo/src/decl/mod.rs", "mod x;\npub trait T {\n    fn f(&self);\n}\n");
    t.file("crates/demo/src/decl/x.rs", "pub struct X;\n");
    t.file("crates/demo/tests/long.rs", &lines(1_501));
    t.file("crates/demo/tests/part_1.rs", &lines(3));
    t.file("crates/demo/src/misc.rs", &lines(3));
    t.file("crates/demo/src/win32.rs", &lines(3));
    t.crate_dir("shell-win32");
    t.file("crates/shell-win32/src/tray/core.rs", &format!("#![allow(clippy::too_many_lines)]\n{}", lines(1_200)));

    let m = measure(&t.0);
    assert_eq!(
        keys_of(&m),
        vec![
            "src 1001 crates/demo/src/big.rs",
            "src 2 crates/demo/src/root.rs",
            "inline-test 202 crates/demo/src/inline.rs",
            "test 1501 crates/demo/tests/long.rs",
            "name 0 crates/demo/src/misc.rs",
            "name 0 crates/demo/tests/part_1.rs",
        ]
    );
    assert!(m.hard_failures.is_empty(), "{:?}", m.hard_failures);
}

#[test]
fn size_budget_counts_long_fn_allows_and_rejects_file_level_allows() {
    let t = TempTree::new("allows");
    t.crate_dir("demo");
    let allow = "#[allow(clippy::too_many_lines)]\nfn f() {}\n";
    t.file("crates/demo/src/lib.rs", &format!("#![cfg_attr(not(test), warn(clippy::too_many_lines))]\n{allow}{allow}"));
    t.file("crates/demo/src/bad.rs", "#![allow(clippy::too_many_lines)]\n");
    let tests = format!("#[cfg(test)]\nmod tests {{\n{allow}}}\n");
    t.file("crates/demo/src/with_tests.rs", &tests);
    let wide = "#[allow(clippy::too_many_lines)]\nmod wide;\n#[allow(clippy::too_many_lines)]\nimpl S {}\n";
    t.file("crates/demo/src/wide_allows.rs", wide);
    t.crate_dir("shell-win32");
    t.file("crates/shell-win32/src/tray/mod.rs", "#[allow(clippy::too_many_lines)]\nmod core;\n");
    t.file("crates/shell-win32/src/tray/core.rs", "fn f() {}\n");

    let m = measure(&t.0);
    assert_eq!(keys_of(&m), vec!["long-fn-allows 2 demo"]);
    let failures = m.hard_failures.join("\n");
    assert_eq!(m.hard_failures.len(), 3, "{failures}");
    assert!(failures.contains("crates/demo/src/bad.rs:1:"));
    assert!(failures.contains("crates/demo/src/wide_allows.rs:1:"));
    assert!(failures.contains("crates/demo/src/wide_allows.rs:3:"));
}

#[test]
fn size_budget_inline_test_block_ignores_braces_in_literals_and_comments() {
    let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    const S: &str = \"}\";\n    const C: char = '}';\n    \
                const R: &str = r#\"}\"#;\n    // }\n    /* } */\n    fn t<'a>(x: &'a str) {}\n}\nfn b() {}\n";
    assert_eq!(inline_test_blocks(text), vec![(1, 9)]);
}

fn violation(kind: Kind, path: &str, value: usize) -> (Key, Violation) {
    let entry = Entry {
        value,
        path: path.to_string(),
    };
    let v = Violation {
        entry,
        limit: 1_000,
        what: "production file",
    };
    ((kind, module_key(path)), v)
}

fn baseline_of(text: &str) -> BTreeMap<Key, Entry> {
    parse_baseline(text).expect("baseline parses")
}

#[test]
fn size_budget_ratchet_only_tightens() {
    let mut m = Measurement::default();
    m.violations.extend([
        violation(Kind::Src, "crates/a/src/grew.rs", 1_300),
        violation(Kind::Src, "crates/a/src/shrank/mod.rs", 1_100),
        violation(Kind::Src, "crates/a/src/same.rs", 1_200),
        violation(Kind::Src, "crates/a/src/new.rs", 1_001),
    ]);
    let baseline = baseline_of(
        "# comment\nsrc 1200 crates/a/src/grew.rs\nsrc 1500 crates/a/src/shrank.rs\n\
         src 1200 crates/a/src/same.rs\nsrc 1400 crates/a/src/fixed.rs\n",
    );
    let out = evaluate(&baseline, &m);
    let joined = out.failures.join("\n");
    assert_eq!(out.failures.len(), 4, "{joined}");
    assert!(joined.contains("grew.rs: src grew to 1300 (baseline 1200)"));
    assert!(joined.contains("shrank/mod.rs: src shrank to 1100 (baseline 1500)"));
    assert!(joined.contains("new.rs: production file 1001 exceeds limit 1000"));
    assert!(joined.contains("fixed.rs: src is within limits now or gone"));
    assert!(out.changed);

    // Tightening keeps growth at its recorded value, lowers shrunk entries, drops fixed ones, and
    // never adds the new violation.
    let rendered = render_baseline(&out.tightened);
    let again = baseline_of(&rendered);
    let values: Vec<String> = again
        .values()
        .map(|e| format!("{} {}", e.value, e.path))
        .collect();
    assert_eq!(
        values,
        vec![
            "1200 crates/a/src/grew.rs",
            "1200 crates/a/src/same.rs",
            "1100 crates/a/src/shrank/mod.rs",
        ]
    );
    let after = evaluate(&again, &m);
    assert_eq!(after.failures.len(), 2, "{}", after.failures.join("\n"));
}

#[test]
fn size_budget_baseline_rejects_malformed_lines() {
    assert!(parse_baseline("src 12\n").is_err());
    assert!(parse_baseline("bogus 1 crates/a.rs\n").is_err());
    assert!(parse_baseline("src x crates/a.rs\n").is_err());
    assert!(parse_baseline("src 1 crates/a/mod.rs\nsrc 2 crates/a.rs\n").is_err());
}

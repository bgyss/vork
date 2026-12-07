//! Build the help index from the same Slang modules the renderer embeds.
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::Path,
};

const NOTES: &str = "../../docs/help/std-slang.txt";

pub fn generate(out: &Path) {
    println!("cargo:rerun-if-changed={NOTES}");
    let notes = fs::read_to_string(NOTES)
        .expect("read std Slang help notes")
        .replace("\r\n", "\n");
    let modules = vork_scene::libraries::library("std").unwrap().modules;
    let index = generate_index(&notes, modules.iter().map(|m| (m.name, m.source, m.material)));
    fs::write(out.join("std-help.rs"), index).expect("write std Slang help");
}

pub(crate) fn generate_index<'a>(
    notes: &str,
    modules: impl IntoIterator<Item = (&'a str, &'a str, bool)>,
) -> String {
    let mut notes: BTreeMap<_, _> = notes
        .split("\n[")
        .skip(1)
        .map(|section| section.split_once("]\n").expect("std help section"))
        .collect();
    let mut index = String::from("&[\n");
    for (name, source, material) in modules {
        let mut meanings = BTreeMap::new();
        let mut examples = BTreeMap::new();
        let mut text = format!("{name}\n\n");
        if let Some(section) = notes.remove(name) {
            for line in section
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
            {
                let (key, value) = line.split_once(": ").expect("std help note");
                let previous = if let Some(function) = key.strip_prefix("example ") {
                    examples.insert(function, value)
                } else {
                    meanings.insert(key, value)
                };
                assert!(previous.is_none() && !value.is_empty(), "{name}: {line}");
            }
        }
        let source = without_comments(source);
        let signatures = signatures(&source, material);
        if material {
            text.push_str("The renderer supplies the context and stage inputs. Stage calls are shown inside the program module.\n\n");
        }
        if signatures.is_empty() {
            text.push_str("This module declares no public Slang functions.\n");
        } else if !material {
            writeln!(text, "import {};\n", name.replace('/', ".")).unwrap();
        }
        let mut documented_options = BTreeSet::new();
        let option_fields = OnceCell::new();
        for signature in &signatures {
            let (head, params) = signature.split_once('(').unwrap();
            let function = head
                .split_once('<')
                .map_or(head, |(head, _)| head)
                .split_whitespace()
                .last()
                .unwrap();
            writeln!(text, "{signature}").unwrap();
            let mut required = Vec::new();
            for parameter in parameters(params.strip_suffix(')').unwrap()) {
                let (declaration, default) = parameter
                    .split_once('=')
                    .map_or((parameter, None), |(decl, value)| {
                        (decl.trim_end(), Some(value))
                    });
                let argument = declaration
                    .split('[')
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .last()
                    .unwrap();
                let meaning = meanings
                    .get(format!("{function}.{argument}").as_str())
                    .or_else(|| meanings.get(argument))
                    .unwrap_or_else(|| {
                        panic!("{name}/{function}: document parameter {argument} in {NOTES}")
                    });
                writeln!(text, "  {argument} — {meaning}").unwrap();
                if let Some(options) = declaration.split_whitespace().next()
                    && options.ends_with("Options")
                    && documented_options.insert(options)
                {
                    let fields = option_fields.get_or_init(|| {
                        vork_slang::Compiler::discover()
                            .initialized_fields(&source, |ty| ty.ends_with("Options"))
                            .unwrap_or_else(|err| panic!("{name}: reflect options: {err:#}"))
                    });
                    let fields = fields.get(options)
                        .filter(|fields| !fields.is_empty())
                        .unwrap_or_else(|| panic!("{name}: {options} has no public fields"));
                    write_options(&mut text, fields, options, function, &meanings);
                }
                if default.is_none() {
                    required.push((declaration, argument));
                }
            }
            if let Some(example) = examples.remove(function) {
                writeln!(text, "  Example  {example}\n").unwrap();
            } else {
                let declarations = required.iter().map(|(decl, _)| *decl).collect::<Vec<_>>();
                let arguments = required.iter().map(|(_, arg)| *arg).collect::<Vec<_>>();
                if !declarations.is_empty() {
                    writeln!(text, "  Given {}.", declarations.join(", ")).unwrap();
                }
                writeln!(text, "  Example  {function}({});\n", arguments.join(", ")).unwrap();
            }
        }
        assert!(
            examples.is_empty(),
            "{name}: unmatched examples {examples:?}"
        );
        writeln!(index, "    ({name:?}, {text:?}),").unwrap();
    }
    assert!(
        notes.is_empty(),
        "unknown std help modules: {:?}",
        notes.keys()
    );
    index.push_str("]\n");
    index
}

fn write_options(
    text: &mut String,
    fields: &[(String, String)],
    options: &str,
    function: &str,
    meanings: &BTreeMap<&str, &str>,
) {
    writeln!(text, "  {options} fields and defaults").unwrap();
    for (field, declaration) in fields {
        let meaning = meanings
            .get(format!("{function}.{field}").as_str())
            .or_else(|| meanings.get(field.as_str()))
            .unwrap_or_else(|| panic!("{options}: document field {field} in {NOTES}"));
        writeln!(text, "    {declaration} — {meaning}").unwrap();
    }
}

fn without_comments(mut source: &str) -> String {
    let mut code = String::new();
    while let Some(offset) = source.find('/') {
        let (before, after) = source.split_at(offset);
        code.push_str(before);
        if let Some(comment) = after.strip_prefix("//") {
            source = comment.find('\n').map_or("", |end| &comment[end..]);
        } else if let Some(comment) = after.strip_prefix("/*") {
            source = comment.split_once("*/").expect("closed Slang comment").1;
            code.push(' ');
        } else {
            code.push('/');
            source = &after[1..];
        }
    }
    code.push_str(source);
    code
}

fn signatures(source: &str, program: bool) -> Vec<String> {
    // Directives are line-based, unlike the declarations that remain.
    let mut continuation = false;
    let source = source
        .lines()
        .filter(|line| {
            let directive = continuation || line.trim_start().starts_with('#');
            continuation = directive && line.trim_end().ends_with('\\');
            !directive
        })
        .collect::<Vec<_>>()
        .join("\n");

    let mut signatures = Vec::new();
    let (mut start, mut scope, mut group) = (0, 0usize, 0usize);
    let (mut quote, mut escaped) = (None, false);
    for (offset, token) in source.char_indices() {
        if let Some(end) = quote {
            if !escaped && token == end {
                quote = None;
            }
            escaped = !escaped && token == '\\';
            continue;
        }
        match token {
            '"' | '\'' => quote = Some(token),
            '(' | '[' if scope == 0 => group += 1,
            ')' | ']' if scope == 0 => group = group.saturating_sub(1),
            '{' | ';' if scope == 0 && group == 0 => {
                if let Some(signature) = function_signature(&source[start..offset], program) {
                    signatures.push(signature);
                }
                if token == '{' {
                    scope = 1;
                }
                start = offset + 1;
            }
            '{' if scope != 0 => scope += 1,
            '}' if scope != 0 => {
                scope -= 1;
                if scope == 0 {
                    start = offset + 1;
                }
            }
            _ => {}
        }
    }
    signatures
}

fn function_signature(mut declaration: &str, program: bool) -> Option<String> {
    declaration = declaration.trim_start();
    // Slang attributes decorate the following declaration.
    while let Some(attribute) = declaration.strip_prefix('[') {
        let end = outer_delimiters(attribute, ']').next()?;
        declaration = attribute[end + 1..].trim_start();
    }

    // The bundled program hooks are author-facing even when Slang visibility
    // is implicit because the renderer calls them within the same module.
    let visibility = declaration.split_whitespace().next()?;
    if matches!(visibility, "public" | "export") {
        declaration = declaration[visibility.len()..].trim_start();
    } else if !program
        || !declaration
            .split_whitespace()
            .nth(1)
            .and_then(|token| token.split(['(', '<']).next())
            .is_some_and(|name| {
                matches!(
                    name,
                    "surface"
                        | "environment"
                        | "medium"
                        | "camera"
                        | "view"
                        | "composite"
                        | "displace"
                        | "lit"
                        | "aov"
                        | "compute"
                )
            })
    {
        return None;
    }

    let open = declaration.find(['(', '='])?;
    let parameters = declaration[open..].strip_prefix('(')?;
    let end = open + 1 + outer_delimiters(parameters, ')').next()?;
    Some(
        declaration[..=end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn outer_delimiters(source: &str, delimiter: char) -> impl Iterator<Item = usize> + '_ {
    let mut depth = 0;
    source.char_indices().filter_map(move |(i, c)| {
        if depth == 0 && c == delimiter {
            return Some(i);
        }
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            _ => {}
        }
        None
    })
}

fn parameters(source: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    outer_delimiters(source, ',')
        .chain(std::iter::once(source.len()))
        .map(move |end| {
            let parameter = source[start..end].trim();
            start = end + 1;
            parameter
        })
        .filter(|parameter| !parameter.is_empty())
}

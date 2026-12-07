//! The one reader of the pinned Slang's `-dump-ast` output. Slang 2026.21 has
//! no JSON form of its AST, and its JSON reflection erases enums and field
//! initializers, so this dump is the only structured record of declarations.
//! Its grammar: records `Kind:N {` ... `}`; inside, one `    key : value` per
//! line, where a value is the rest of the line or, when it is `{`, a list of
//! record ids (or null), one per line, closed by `}`. Every record is parsed
//! against that grammar; a line outside it fails the read with the record and
//! line named, and a field read in a shape it does not have names both.
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) struct Ast<'a> {
    records: BTreeMap<&'a str, Record<'a>>,
}

pub(crate) struct Record<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    fields: Vec<(&'a str, Value<'a>)>,
}

enum Value<'a> {
    Line(&'a str),
    List(Vec<Option<&'a str>>),
}

/// A record's `SourceLoc(N) FILE:LINE`: N is the compiler's offset of the
/// token that starts the record; the file is absent for a module's own loc.
pub(crate) struct Loc<'a> {
    pub offset: usize,
    pub file: Option<&'a str>,
    pub line: Option<u32>,
}

fn is_id(text: &str) -> bool {
    text.split_once(':').is_some_and(|(kind, number)| {
        kind.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !number.is_empty()
            && number.chars().all(|c| c.is_ascii_digit())
    })
}

fn is_key(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl<'a> Ast<'a> {
    pub fn parse(text: &'a str, origin: &Path) -> Result<Self> {
        let shape = |number: usize, line: &str, expected: &str| {
            anyhow!("Slang AST {} line {}: expected {expected}, found {line:?}", origin.display(), number + 1)
        };
        let mut records = BTreeMap::new();
        let mut lines = text.lines().enumerate();
        while let Some((number, line)) = lines.next() {
            if line.is_empty() {
                continue;
            }
            let id = line.strip_suffix(" {").filter(|id| is_id(id))
                .ok_or_else(|| shape(number, line, "a record header `Kind:N {`"))?;
            let mut fields = Vec::new();
            loop {
                let (number, line) = lines.next()
                    .with_context(|| format!("Slang AST {}: record {id} is not closed", origin.display()))?;
                if line == "}" {
                    break;
                }
                // An empty value (`declRef : `) may lose its trailing space.
                let (key, value) = line.strip_prefix("    ")
                    .and_then(|line| line.split_once(" : ").or_else(|| line.strip_suffix(" :").map(|key| (key, ""))))
                    .filter(|(key, _)| is_key(key))
                    .ok_or_else(|| shape(number, line, &format!("a field `    key : value` of {id}")))?;
                if value.trim() != "{" {
                    fields.push((key, Value::Line(value)));
                    continue;
                }
                let mut items = Vec::new();
                loop {
                    let (number, line) = lines.next()
                        .with_context(|| format!("Slang AST {}: list {id}.{key} is not closed", origin.display()))?;
                    if line == "    }" {
                        break;
                    }
                    let item = line.strip_prefix("        ")
                        .ok_or_else(|| shape(number, line, &format!("an item of {id}.{key}")))?;
                    let (item, closed) = item.strip_suffix('}').map_or((item, false), |item| (item, true));
                    let item = item.strip_suffix(',').unwrap_or(item);
                    match item {
                        "null" => items.push(None),
                        item if is_id(item) => items.push(Some(item)),
                        _ => return Err(shape(number, line, &format!("a record id or null in {id}.{key}"))),
                    }
                    if closed {
                        break;
                    }
                }
                fields.push((key, Value::List(items)));
            }
            let kind = id.split_once(':').map_or(id, |(kind, _)| kind);
            ensure!(records.insert(id, Record { id, kind, fields }).is_none(),
                "Slang AST {}: record {id} appears twice", origin.display());
        }
        Ok(Self { records })
    }

    pub fn of_kind<'s>(&'s self, kind: &'s str) -> impl Iterator<Item = &'s Record<'a>> {
        self.records.values().filter(move |record| record.kind == kind)
    }

    pub fn get(&self, id: &str) -> Result<&Record<'a>> {
        self.records.get(id).with_context(|| format!("Slang AST references {id}, which it does not contain"))
    }

    /// The record a field names, or None for `null`.
    pub fn reference(&self, record: &Record<'a>, key: &str) -> Result<Option<&Record<'a>>> {
        record.reference(key)?.map(|id| self.get(id)).transpose()
    }

    /// The module the dump describes: its one ModuleDecl.
    pub fn module(&self) -> Result<&Record<'a>> {
        let mut modules = self.of_kind("ModuleDecl");
        let module = modules.next().context("Slang AST has no ModuleDecl")?;
        ensure!(modules.next().is_none(), "Slang AST has more than one ModuleDecl");
        Ok(module)
    }

    /// Declarations a record contains, in its `_directMemberDecls` order.
    pub fn members(&self, record: &Record<'a>) -> Result<Vec<&Record<'a>>> {
        record.list("_directMemberDecls")?.iter().flatten().map(|id| self.get(id)).collect()
    }

    /// A declaration's type expression: the first entry of its `type` pair.
    pub fn type_expression(&self, record: &Record<'a>) -> Result<&Record<'a>> {
        let id = record.list("type")?.first().copied().flatten()
            .with_context(|| format!("Slang AST {}: type has no expression", record.id))?;
        self.get(id)
    }

    /// Every record a record reaches through its id-valued fields, itself
    /// included (an expression and its operands).
    pub fn reachable<'s>(&'s self, record: &'s Record<'a>) -> Result<Vec<&'s Record<'a>>> {
        let mut seen = BTreeMap::new();
        let mut pending = vec![record];
        while let Some(record) = pending.pop() {
            if seen.insert(record.id, record).is_some() {
                continue;
            }
            for (_, value) in &record.fields {
                match value {
                    Value::Line(text) if is_id(text) => pending.push(self.get(text)?),
                    Value::List(items) => for id in items.iter().flatten() {
                        pending.push(self.get(id)?);
                    },
                    Value::Line(_) => {}
                }
            }
        }
        Ok(seen.into_values().collect())
    }
}

impl<'a> Record<'a> {
    fn value(&self, key: &str) -> Result<&Value<'a>> {
        self.fields.iter().find(|(name, _)| *name == key).map(|(_, value)| value)
            .with_context(|| format!("Slang AST {} has no {key} field", self.id))
    }

    /// A one-line field's text.
    pub fn line(&self, key: &str) -> Result<&'a str> {
        match self.value(key)? {
            Value::Line(text) => Ok(text),
            Value::List(_) => bail!("Slang AST {}: {key} is a list, expected one value", self.id),
        }
    }

    pub fn list(&self, key: &str) -> Result<&[Option<&'a str>]> {
        match self.value(key)? {
            Value::List(items) => Ok(items),
            Value::Line(text) => bail!("Slang AST {}: {key} is {text:?}, expected a list", self.id),
        }
    }

    /// A field naming one record, or None for `null`.
    pub fn reference(&self, key: &str) -> Result<Option<&'a str>> {
        match self.line(key)? {
            "null" => Ok(None),
            id if is_id(id) => Ok(Some(id)),
            text => bail!("Slang AST {}: {key} is {text:?}, expected a record id or null", self.id),
        }
    }

    pub fn parent(&self) -> Result<Option<&'a str>> {
        self.reference("parentDecl")
    }

    /// `nameAndLoc : NameLoc{"NAME", SourceLoc(...) }`.
    pub fn name(&self) -> Result<&'a str> {
        let text = self.line("nameAndLoc")?;
        text.strip_prefix("NameLoc{\"").and_then(|rest| rest.split_once('"')).map(|(name, _)| name)
            .filter(|name| !name.is_empty())
            .with_context(|| format!("Slang AST {}: nameAndLoc is {text:?}, expected NameLoc{{\"NAME\", ...}}", self.id))
    }

    /// `loc : SourceLoc(N) FILE:LINE`, or `SourceLoc(N)` alone.
    pub fn loc(&self) -> Result<Loc<'a>> {
        let text = self.line("loc")?;
        let parsed = text.strip_prefix("SourceLoc(").and_then(|rest| rest.split_once(')')).and_then(|(offset, rest)| {
            let offset = offset.parse().ok()?;
            let rest = rest.trim();
            if rest.is_empty() {
                return Some(Loc { offset, file: None, line: None });
            }
            let (file, line) = rest.rsplit_once(':')?;
            let line = line.parse().ok()?;
            (!file.is_empty()).then_some(Loc { offset, file: Some(file), line: Some(line) })
        });
        parsed.with_context(|| format!("Slang AST {}: loc is {text:?}, expected SourceLoc(N) FILE:LINE", self.id))
    }

    /// The kinds of a declaration's modifiers (PublicModifier, ...).
    pub fn modifier_kinds(&self) -> Result<Vec<&'a str>> {
        Ok(self.list("modifiers")?.iter().flatten()
            .map(|id| id.split_once(':').map_or(*id, |(kind, _)| kind)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Records as Slang 2026.21 writes them (help.slang, a public enum field).
    const DUMP: &str = "ModuleDecl:0 {
    loc : SourceLoc(5492968) help.slang:1
    modifiers :  {
    }
    parentDecl : null
    nameAndLoc : NameLoc{\"help\", SourceLoc(0) }
    _directMemberDecls :  {
        EnumDecl:1,
        VarDecl:7}
    languageVersion : 2025
}
EnumDecl:1 {
    loc : SourceLoc(5492973) help.slang:1
    modifiers :  {
        PublicModifier:5
    }
    parentDecl : ModuleDecl:0
    nameAndLoc : NameLoc{\"Finish\", SourceLoc(5492973) help.slang:1 }
    _directMemberDecls :  {
    }
    aliasedType :  {
        null,
        null
    }
}
PublicModifier:5 {
    loc : SourceLoc(5493009) help.slang:2
    keywordName : \"public\"
}
VarDecl:7 {
    loc : SourceLoc(5493101) /work/dir/help.slang:4
    modifiers :  {
    }
    parentDecl : ModuleDecl:0
    nameAndLoc : NameLoc{\"finish\", SourceLoc(5493101) /work/dir/help.slang:4 }
    type :  {
        VarExpr:15,
        null
    }
    initExpr : InvokeExpr:16
    val : null
}
VarExpr:15 {
    loc : SourceLoc(5493094) help.slang:4
    type : rvalue null
    declRef :
}
InvokeExpr:16 {
    loc : SourceLoc(5493118) help.slang:4
    type : rvalue null
    arguments :  {
        IntegerLiteralExpr:19
    }
    functionExpr : VarExpr:15
}
IntegerLiteralExpr:19 {
    loc : SourceLoc(5493149) help.slang:4
    type : rvalue null
    value : -3
}
";

    #[test]
    fn reads_records_fields_lists_and_locations() -> Result<()> {
        let ast = Ast::parse(DUMP, Path::new("help.slang-ast"))?;
        let module = ast.module()?;
        assert_eq!(module.name()?, "help");
        assert!(module.loc()?.file.is_some());
        let members = ast.members(module)?;
        assert_eq!(members.iter().map(|record| record.id).collect::<Vec<_>>(), ["EnumDecl:1", "VarDecl:7"]);
        let finish = members[0];
        assert_eq!((finish.kind, finish.name()?, finish.parent()?), ("EnumDecl", "Finish", Some("ModuleDecl:0")));
        assert_eq!(finish.modifier_kinds()?, ["PublicModifier"]);
        assert!(ast.members(finish)?.is_empty());
        let field = members[1];
        let loc = field.loc()?;
        assert_eq!((loc.offset, loc.file), (5493101, Some("/work/dir/help.slang")));
        assert_eq!(ast.type_expression(field)?.id, "VarExpr:15");
        let initializer = ast.reference(field, "initExpr")?.context("initializer")?;
        let mut reached: Vec<_> = ast.reachable(initializer)?.iter().map(|record| record.id).collect();
        reached.sort();
        assert_eq!(reached, ["IntegerLiteralExpr:19", "InvokeExpr:16", "VarExpr:15"]);
        assert_eq!(ast.get("IntegerLiteralExpr:19")?.line("value")?, "-3");
        assert_eq!(ast.get("VarExpr:15")?.line("declRef")?, "");
        Ok(())
    }

    #[test]
    fn a_shape_outside_the_grammar_is_named() {
        let error = |text: &str| Ast::parse(text, Path::new("p.slang-ast")).err().map(|error| format!("{error:#}"));
        // The type field indented by two spaces, not four.
        let indented = DUMP.replace("    type :  {\n        VarExpr:15", "  type :  {\n        VarExpr:15");
        assert!(error(&indented).is_some_and(|e| e.contains("line 36") && e.contains("field `    key : value` of VarDecl:7")), "{indented}");
        let unclosed = DUMP.replace("        null\n    }\n    initExpr", "        null\n    initExpr");
        assert!(error(&unclosed).is_some_and(|e| e.contains("an item of VarDecl:7.type")));
        assert!(error(&DUMP.replace("VarDecl:7 {", "VarDecl 7 {")).is_some_and(|e| e.contains("record header")));
        assert!(error(DUMP.trim_end().strip_suffix('}').unwrap()).is_some_and(|e| e.contains("IntegerLiteralExpr:19 is not closed")));
        // A field read in a shape it does not have.
        let ast = Ast::parse(DUMP, Path::new("p.slang-ast")).unwrap();
        let field = ast.get("VarDecl:7").unwrap();
        assert!(format!("{:#}", field.list("initExpr").unwrap_err()).contains("expected a list"));
        assert!(format!("{:#}", field.line("type").unwrap_err()).contains("is a list"));
        assert!(format!("{:#}", ast.get("VarExpr:15").unwrap().name().unwrap_err()).contains("no nameAndLoc"));
    }
}

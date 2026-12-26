//! Compiles `fix`, `transform` and `rewriters`.

use std::collections::{BTreeMap, BTreeSet};

use regex_automata::meta::Regex;
use serde_json::{Map, Value};
use xpd_rule_ir::{
    CaptureId, Expansion, LetterCase, Rewriter, Separator, Template, TemplateFix, TemplatePart,
    TextChange, TextPattern, Transform, Variable, last_indent,
};

use crate::compiler::Compiler;
use crate::lower::{Names, known_keys, object, text};
use crate::share::number;

const REWRITER_KEYS: &[&str] = &["id", "rule", "fix", "transform", "constraints", "utils"];
const EXPANSION_KEYS: &[&str] = &[
    "pattern", "kind", "regex", "nthChild", "inside", "has", "precedes", "follows", "all", "any",
    "not", "matches", "stopBy",
];

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte == b'_'
}

/// Whether `$$$` comes before the name that `text` starts with, the name, and the length of both.
fn metavariable(text: &str) -> Option<(bool, &str, usize)> {
    let dollars = text
        .bytes()
        .take(3)
        .take_while(|byte| *byte == b'$')
        .count();
    let rest = &text[dollars..];
    let name = rest
        .bytes()
        .take_while(|byte| is_name_start(*byte) || byte.is_ascii_digit())
        .count();
    let starts = rest.bytes().next().is_some_and(is_name_start);
    (dollars > 0 && starts).then(|| (dollars == 3, &rest[..name], dollars + name))
}

/// The arguments of `name($SOURCE, key=value)`, the short form of a transform.
fn short_form(transform: &str) -> Option<(&str, Value)> {
    let (name, rest) = transform.trim().split_once('(')?;
    let rest = rest.strip_suffix(')').unwrap_or(rest);
    let (source, rest) = rest.split_once(',')?;
    let mut options = Map::new();
    options.insert("source".to_owned(), source.trim().into());
    let mut rest = rest.trim();
    while !rest.is_empty() {
        let (key, value) = rest.split_once('=')?;
        let value = value.trim_start();
        let closing = match value.chars().next()? {
            '[' => Some(']'),
            quote @ ('\'' | '"') => Some(quote),
            _ => None,
        };
        let end = match closing {
            Some(closing) => value[1..].find(closing)? + 2,
            None => value.find(',').unwrap_or(value.len()),
        };
        let parsed = serde_saphyr::from_str(&value[..end]).ok()?;
        options.insert(key.trim().to_owned(), parsed);
        rest = value[end..].trim_start().trim_start_matches(',').trim();
    }
    Some((name.trim(), options.into()))
}

fn letter_case(name: &str) -> Result<LetterCase, String> {
    Ok(match name {
        "lowerCase" => LetterCase::Lower,
        "upperCase" => LetterCase::Upper,
        "capitalize" => LetterCase::Capitalize,
        "camelCase" => LetterCase::Camel,
        "snakeCase" => LetterCase::Snake,
        "kebabCase" => LetterCase::Kebab,
        "pascalCase" => LetterCase::Pascal,
        _ => return Err(format!("unknown case `{name}`")),
    })
}

fn separator(name: &Value) -> Result<Separator, String> {
    Ok(match name.as_str() {
        Some("caseChange") => Separator::CaseChange,
        Some("dash") => Separator::Dash,
        Some("dot") => Separator::Dot,
        Some("slash") => Separator::Slash,
        Some("space") => Separator::Space,
        Some("underscore") => Separator::Underscore,
        _ => return Err(format!("unknown separator {name}")),
    })
}

fn required<'a>(options: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    let value = options.get(key);
    let value = value.ok_or_else(|| format!("a transform has no `{key}`"))?;
    text(value, key)
}

fn character(options: &Map<String, Value>, key: &str) -> Result<Option<i32>, String> {
    let wrong = || format!("`{key}` is not a small number");
    let value = options.get(key).filter(|value| !value.is_null());
    value
        .map(|value| {
            let number = value.as_i64().ok_or_else(wrong)?;
            i32::try_from(number).map_err(|_| wrong())
        })
        .transpose()
}

/// `transforms` in an order where each one comes after those that it reads.
fn ordered(mut waiting: BTreeMap<CaptureId, Transform>) -> Result<Vec<Transform>, String> {
    let mut ordered = Vec::with_capacity(waiting.len());
    while !waiting.is_empty() {
        let ready = waiting
            .iter()
            .find(|(_, transform)| match transform.source {
                Variable::One(source) | Variable::Many(source) | Variable::Made(source) => {
                    !waiting.contains_key(&source)
                }
            });
        let ready = *ready.ok_or("a transform reads itself")?.0;
        ordered.extend(waiting.remove(&ready));
    }
    Ok(ordered)
}

type Fixes = (Option<TemplateFix>, Vec<Rewriter>);

impl Compiler {
    /// The first fix of a rule document, with the rewriters that its transforms name.
    pub(crate) fn document_fix(
        &mut self,
        document: &Value,
        names: &Names<'_>,
    ) -> Result<Fixes, String> {
        let present = |key: &str| document.get(key).filter(|value| !value.is_null());
        let Some(fix) = present("fix") else {
            return Ok((None, Vec::new()));
        };
        let sources = match present("rewriters") {
            Some(rewriters) => rewriters.as_array().ok_or("`rewriters` is not a list")?,
            None => &Vec::new(),
        };
        let ids: Vec<&str> = sources
            .iter()
            .map(|rewriter| rewriter.get("id").and_then(Value::as_str))
            .collect::<Option<_>>()
            .ok_or("a rewriter has no `id`")?;
        let mut rewriters = Vec::with_capacity(sources.len());
        for source in sources {
            known_keys(object(source, "rewriters")?, REWRITER_KEYS)?;
            let own = source.get("utils").and_then(Value::as_object);
            if own.is_some() && names.local.is_some() {
                return Err("a rewriter and its rule both have `utils`".to_owned());
            }
            let mut names = names.clone();
            if own.is_some() {
                names.scope = self.next_scope();
                names.local = own;
            }
            rewriters.push(Rewriter {
                matcher: self.document_rule(source, &names)?,
                fix: self.fix(&source["fix"], source.get("transform"), &ids, &names)?,
            });
        }
        let fix = self.fix(fix, present("transform"), &ids, names)?;
        Ok((Some(fix), rewriters))
    }

    fn fix(
        &mut self,
        fix: &Value,
        transforms: Option<&Value>,
        rewriters: &[&str],
        names: &Names<'_>,
    ) -> Result<TemplateFix, String> {
        let (template, expand_start, expand_end) = match fix {
            Value::String(template) => (template.as_str(), None, None),
            Value::Object(_) | Value::Array(_) => {
                let fix = fix.as_array().map_or(Some(fix), |fixes| fixes.first());
                let fix = object(fix.ok_or("`fix` is empty")?, "fix")?;
                known_keys(fix, &["template", "title", "expandStart", "expandEnd"])?;
                let template = fix.get("template").ok_or("`fix` has no `template`")?;
                (
                    text(template, "template")?,
                    self.expansion(fix.get("expandStart"), names)?,
                    self.expansion(fix.get("expandEnd"), names)?,
                )
            }
            _ => return Err("`fix` is neither a text nor an object".to_owned()),
        };
        let mut made = BTreeMap::new();
        if let Some(transforms) = transforms.filter(|all| !all.is_null()) {
            for (name, transform) in object(transforms, "transform")? {
                let name = self.shared.capture(name);
                let (source, change) = self.transform(transform, rewriters)?;
                made.insert(
                    name,
                    Transform {
                        name,
                        source,
                        change,
                    },
                );
            }
        }
        let transforms = ordered(made)?;
        Ok(TemplateFix {
            template: self.template_text(template, &transforms),
            transforms,
            expand_start,
            expand_end,
        })
    }

    fn expansion(
        &mut self,
        expansion: Option<&Value>,
        names: &Names<'_>,
    ) -> Result<Option<Expansion>, String> {
        let Some(expansion) = expansion.filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        let expansion = object(expansion, "expandStart or expandEnd")?;
        known_keys(expansion, EXPANSION_KEYS)?;
        let (then, stop) = self.relative(expansion, names, &mut BTreeSet::new())?;
        Ok(Some(Expansion { then, stop }))
    }

    fn template_text(&mut self, text: &str, transforms: &[Transform]) -> Template {
        let mut template = Template::default();
        let (mut copied, mut at) = (0, 0);
        let mut texts = Vec::new();
        while let Some(dollar) = text[at..].find('$') {
            let start = at + dollar;
            let Some((many, name, length)) = metavariable(&text[start..]) else {
                at = start + 1;
                continue;
            };
            let name = self.shared.capture(name);
            let variable = if many {
                Variable::Many(name)
            } else if transforms.iter().any(|transform| transform.name == name) {
                Variable::Made(name)
            } else {
                Variable::One(name)
            };
            texts.push(text[copied..start].to_owned());
            template.parts.push(TemplatePart {
                variable,
                indent: last_indent(&text[..start]),
                tail: String::new(),
            });
            at = start + length;
            copied = at;
        }
        texts.push(text[copied..].to_owned());
        let mut texts = texts.into_iter();
        template.head = texts.next().unwrap_or_default();
        for (part, tail) in template.parts.iter_mut().zip(texts) {
            part.tail = tail;
        }
        template
    }

    fn transform(
        &mut self,
        transform: &Value,
        rewriters: &[&str],
    ) -> Result<(Variable, TextChange), String> {
        let short;
        let (kind, options) = if let Some(transform) = transform.as_str() {
            let parsed = short_form(transform);
            short = parsed.ok_or_else(|| format!("wrong transform `{transform}`"))?;
            (short.0, &short.1)
        } else {
            let all = object(transform, "transform")?;
            let mut all = all.iter();
            match (all.next(), all.next()) {
                (Some((kind, options)), None) => (kind.as_str(), options),
                _ => return Err("a transform is not one operation".to_owned()),
            }
        };
        let options = object(options, kind)?;
        let source = required(options, "source")?;
        let source = match metavariable(source) {
            Some((many, name, length)) if length == source.len() && !name.starts_with('_') => {
                let name = self.shared.capture(name);
                if many {
                    Variable::Many(name)
                } else {
                    Variable::One(name)
                }
            }
            _ => return Err(format!("wrong transform source `{source}`")),
        };
        let change = match kind {
            "replace" => {
                known_keys(options, &["source", "replace", "by"])?;
                let pattern = required(options, "replace")?;
                Regex::new(pattern).map_err(|error| error.to_string())?;
                let pattern = self.shared.regex(TextPattern {
                    pattern: pattern.to_owned(),
                    literals: Vec::new(),
                    anchored: false,
                });
                TextChange::Replace {
                    pattern,
                    by: required(options, "by")?.to_owned(),
                }
            }
            "substring" => {
                known_keys(options, &["source", "startChar", "endChar"])?;
                TextChange::Substring {
                    start: character(options, "startChar")?,
                    end: character(options, "endChar")?,
                }
            }
            "convert" => {
                known_keys(options, &["source", "toCase", "separatedBy"])?;
                let separators = options.get("separatedBy").filter(|value| !value.is_null());
                let separators = separators.map(|separators| {
                    let separators = separators.as_array();
                    let separators = separators.ok_or("`separatedBy` is not a list")?;
                    separators
                        .iter()
                        .map(separator)
                        .collect::<Result<_, String>>()
                });
                TextChange::Convert {
                    case: letter_case(required(options, "toCase")?)?,
                    separators: separators.transpose()?,
                }
            }
            "rewrite" => {
                known_keys(options, &["source", "rewriters", "joinBy"])?;
                let used = options.get("rewriters").and_then(Value::as_array);
                let used = used.ok_or("a rewrite names no rewriters")?;
                let position = |id: &Value| {
                    let position = rewriters.iter().position(|known| id == known);
                    let position = position.ok_or_else(|| format!("unknown rewriter {id}"))?;
                    Ok(number(position))
                };
                let join = options.get("joinBy").filter(|value| !value.is_null());
                TextChange::Rewrite {
                    rewriters: used.iter().map(position).collect::<Result<_, String>>()?,
                    join: join
                        .map(|join| text(join, "joinBy").map(str::to_owned))
                        .transpose()?,
                }
            }
            _ => return Err(format!("unknown transform `{kind}`")),
        };
        Ok((source, change))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn metavariables_start_with_a_capital() {
        assert_eq!(metavariable("$A1.b"), Some((false, "A1", 3)));
        assert_eq!(metavariable("$$$ARGS)"), Some((true, "ARGS", 7)));
        assert_eq!(metavariable("$$OP"), Some((false, "OP", 4)));
        assert_eq!(metavariable("$5"), None);
        assert_eq!(metavariable("$name"), None);
    }

    #[test]
    fn a_short_transform_has_the_options_of_the_long_one() {
        let options = json!({"source": "$A", "replace": r"\((\d),", "by": "$1"});
        let short = r#"replace($A, replace='\((\d),', by="$1")"#;
        assert_eq!(short_form(short), Some(("replace", options)));
        let options = json!({"source": "$$$A", "rewriters": ["a", "b"], "joinBy": ", "});
        let short = "rewrite($$$A, rewriters=[a, b], joinBy=', ')";
        assert_eq!(short_form(short), Some(("rewrite", options)));
        let options = json!({"source": "$A", "startChar": 1, "endChar": -1});
        let short = "substring($A, startChar=1, endChar=-1)";
        assert_eq!(short_form(short), Some(("substring", options)));
        assert_eq!(short_form("$A"), None);
    }
}

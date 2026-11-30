//! Locally defined public JavaScript and TypeScript names.

use std::collections::HashMap;

use crate::javascript;
use crate::syntax::Node;

pub(super) fn public_definitions(module: &Node<'_>, mut record: impl FnMut(&str, usize)) {
    let mut definitions = HashMap::new();
    for item in module.named_children() {
        let declaration = item.field("declaration").unwrap_or(item);
        declaration_names(&declaration, |name, line| {
            definitions.insert(name.to_owned(), line);
        });
    }
    for item in module.named_children() {
        match item.kind().as_ref() {
            "export_statement" if item.field("source").is_none() => {
                if let Some(declaration) = item.field("declaration") {
                    declaration_names(&declaration, &mut record);
                }
                for clause in item
                    .named_children()
                    .filter(|child| child.kind() == "export_clause")
                {
                    for specifier in clause.named_children() {
                        let Some(local) = specifier.field("name") else {
                            continue;
                        };
                        let Some(&line) = definitions.get(local.text().as_ref()) else {
                            continue;
                        };
                        let public = specifier.field("alias").unwrap_or(local);
                        let name =
                            export_key(&public).unwrap_or_else(|| public.text().into_owned());
                        record(&name, line);
                    }
                }
            }
            "expression_statement" => {
                if let Some(assignment) = item.named_children().next() {
                    commonjs_exports(&assignment, &mut record);
                }
            }
            _ => {}
        }
    }
}

fn declaration_names(node: &Node<'_>, mut record: impl FnMut(&str, usize)) {
    match node.kind().as_ref() {
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration"
        | "function_signature"
        | "internal_module" => {
            if let Some(name) = node.field("name") {
                record(&name.text(), name.start_pos().line() + 1);
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            for declarator in node.named_children() {
                if let Some(name) = declarator.field("name") {
                    javascript::binding_names(&name, &mut |binding| {
                        record(&binding.text(), binding.start_pos().line() + 1);
                    });
                }
            }
        }
        _ => {}
    }
}

fn commonjs_exports(assignment: &Node<'_>, record: &mut impl FnMut(&str, usize)) {
    if assignment.kind() != "assignment_expression" {
        return;
    }
    let (Some(left), Some(right)) = (assignment.field("left"), assignment.field("right")) else {
        return;
    };
    let Some(object) = left.field("object") else {
        return;
    };
    let property = left.field("property").or_else(|| {
        left.field("index")
            .filter(|key| javascript::string_literal(key).is_some())
    });
    let Some(property) = property else { return };
    let Some(name) = export_key(&property) else {
        return;
    };
    let owner = object.text();
    if owner == "module" && name == "exports" && right.kind() == "object" {
        for member in right.named_children() {
            let key = match member.kind().as_ref() {
                "shorthand_property_identifier" => Some(member.clone()),
                "pair" => member.field("key"),
                "method_definition" => member.field("name"),
                _ => None,
            };
            if let Some(key) = key
                && let Some(name) = export_key(&key)
            {
                record(&name, key.start_pos().line() + 1);
            }
        }
    } else if (owner == "exports" || is_module_exports(&object))
        && (left.kind() != "subscript_expression"
            || javascript::string_literal(&property).is_some())
    {
        record(&name, property.start_pos().line() + 1);
    }
}

fn export_key(key: &Node<'_>) -> Option<String> {
    javascript::string_literal(key).or_else(|| {
        matches!(
            key.kind().as_ref(),
            "property_identifier" | "shorthand_property_identifier" | "identifier"
        )
        .then(|| key.text().into_owned())
    })
}

fn is_module_exports(object: &Node<'_>) -> bool {
    object
        .field("object")
        .is_some_and(|owner| owner.text() == "module")
        && (object
            .field("property")
            .is_some_and(|key| key.text() == "exports")
            || object
                .field("index")
                .and_then(|key| javascript::string_literal(&key))
                .as_deref()
                == Some("exports"))
}

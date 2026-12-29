// The C4 model of a C4Context / C4Container / C4Component fence, for the text listing. Images are
// drawn by mmdr, which reads C4 natively.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum C4Kind {
    Person,
    System,
    Container,
    Component,
}

impl C4Kind {
    pub fn name(self) -> &'static str {
        match self {
            C4Kind::Person => "person",
            C4Kind::System => "system",
            C4Kind::Container => "container",
            C4Kind::Component => "component",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum C4Shape {
    Box,
    Db,
    Queue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct C4Element {
    pub alias: String,
    pub label: String,
    pub kind: C4Kind,
    pub shape: C4Shape,
    pub external: bool,
    pub tech: Option<String>,
    pub desc: Option<String>,
    /// The boundary it is written in: its position in `C4Model::boundaries`.
    pub boundary: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct C4Boundary {
    pub alias: String,
    pub label: String,
    pub kind: Option<String>,
    /// The boundary it is written in: its position in `C4Model::boundaries`, always before its
    /// own, so boundaries form a tree whatever their aliases (which a source may repeat).
    pub parent: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct C4Rel {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub tech: Option<String>,
    pub bidirectional: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct C4Model {
    pub title: Option<String>,
    pub elements: Vec<C4Element>,
    pub boundaries: Vec<C4Boundary>,
    pub rels: Vec<C4Rel>,
    /// Macros not understood: listed, never fatal.
    pub unknown: Vec<String>,
}

struct Args {
    positional: Vec<String>,
    named: Vec<(String, String)>,
}

impl Args {
    fn named(&self, key: &str) -> Option<String> {
        self.named
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    fn at(&self, i: usize) -> Option<String> {
        self.positional.get(i).cloned()
    }
}

/// Split macro arguments on top-level commas. Only `"` quotes; `$name=value` args are collected by name.
fn split_args(raw: &str) -> Args {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut depth = 0i32;
    for ch in raw.chars() {
        if quoted {
            if ch == '"' {
                quoted = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '"' => quoted = true,
            ',' if depth == 0 => parts.push(std::mem::take(&mut cur)),
            _ => {
                if ch == '(' {
                    depth += 1;
                }
                if ch == ')' {
                    depth -= 1;
                }
                cur.push(ch);
            }
        }
    }
    parts.push(cur);
    let mut args = Args {
        positional: Vec::new(),
        named: Vec::new(),
    };
    for p in parts {
        let t = p.trim();
        let named = t.strip_prefix('$').and_then(|rest| {
            let eq = rest.find('=')?;
            let key = rest[..eq].trim();
            key.chars()
                .all(|c| c.is_alphanumeric() || c == '_')
                .then(|| {
                    (
                        key.to_string(),
                        rest[eq + 1..].trim().trim_matches('"').to_string(),
                    )
                })
        });
        match named {
            Some(pair) => args.named.push(pair),
            None => args.positional.push(t.to_string()),
        }
    }
    args
}

fn element_kind(name: &str) -> Option<(C4Kind, C4Shape)> {
    let kind = match name {
        "Person" => (C4Kind::Person, C4Shape::Box),
        "System" => (C4Kind::System, C4Shape::Box),
        "SystemDb" => (C4Kind::System, C4Shape::Db),
        "SystemQueue" => (C4Kind::System, C4Shape::Queue),
        "Container" => (C4Kind::Container, C4Shape::Box),
        "ContainerDb" => (C4Kind::Container, C4Shape::Db),
        "ContainerQueue" => (C4Kind::Container, C4Shape::Queue),
        "Component" => (C4Kind::Component, C4Shape::Box),
        "ComponentDb" => (C4Kind::Component, C4Shape::Db),
        "ComponentQueue" => (C4Kind::Component, C4Shape::Queue),
        _ => return None,
    };
    Some(kind)
}

fn is_boundary(name: &str) -> bool {
    matches!(
        name,
        "Boundary"
            | "Enterprise_Boundary"
            | "System_Boundary"
            | "Container_Boundary"
            | "Node"
            | "Deployment_Node"
            | "Node_L"
            | "Node_R"
    )
}

fn is_ignored(name: &str) -> bool {
    matches!(
        name,
        "UpdateElementStyle"
            | "UpdateRelStyle"
            | "UpdateLayoutConfig"
            | "UpdateBoundaryStyle"
            | "AddElementTag"
            | "AddRelTag"
            | "SetPropertyHeader"
            | "WithoutPropertyHeader"
            | "AddProperty"
            | "SHOW_LEGEND"
            | "HIDE_STEREOTYPE"
    ) || name.starts_with("LAYOUT_")
}

fn is_rel(name: &str) -> bool {
    if name == "RelIndex" {
        return true;
    }
    let rest = name
        .strip_prefix("BiRel")
        .or_else(|| name.strip_prefix("Rel"));
    let Some(mut rest) = rest else { return false };
    rest = rest.strip_prefix("_Back").unwrap_or(rest);
    for dir in [
        "_U",
        "_D",
        "_L",
        "_R",
        "_Up",
        "_Down",
        "_Left",
        "_Right",
        "_Neighbor",
    ] {
        if let Some(r) = rest.strip_prefix(dir)
            && (r.is_empty() || r == "_Back")
        {
            return true;
        }
    }
    rest.is_empty() || rest == "_Back"
}

/// `Name(args)` with an optional `{` after it: the name, the argument text, and the brace.
fn macro_call(line: &str) -> Option<(&str, &str, bool)> {
    let open = line.find('(')?;
    let name = &line[..open];
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let mut rest = line[open + 1..].trim_end();
    let opens = rest.ends_with('{');
    if opens {
        rest = rest[..rest.len() - 1].trim_end();
    }
    let args = rest.strip_suffix(')')?;
    Some((name.trim_end(), args, opens))
}

pub fn parse_c4(source: &str) -> C4Model {
    let mut model = C4Model::default();
    // Open boundaries, by position in `model.boundaries`.
    let mut stack: Vec<usize> = Vec::new();
    // A `{` may sit on the next line.
    let mut pending: Option<usize> = None;
    for raw in source.split('\n') {
        let line = raw.split("%%").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("C4") && line.chars().all(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        if let Some(title) = line
            .strip_prefix("title ")
            .or_else(|| line.strip_prefix("title\t"))
        {
            model.title = Some(title.trim().to_string());
            continue;
        }
        if line == "{" {
            if let Some(b) = pending.take() {
                stack.push(b);
            }
            continue;
        }
        if line == "}" || line == "}}" {
            stack.pop();
            pending = None;
            continue;
        }
        pending = None;
        let Some((name, raw_args, opens)) = macro_call(line) else {
            model.unknown.push(line.to_string());
            continue;
        };
        let args = split_args(raw_args);
        let base = name.strip_suffix("_Ext").unwrap_or(name);
        let external = name.ends_with("_Ext");
        let boundary = stack.last().copied();
        if let Some((kind, shape)) = element_kind(base) {
            let alias = args
                .at(0)
                .unwrap_or_else(|| format!("el{}", model.elements.len()));
            let label = args
                .at(1)
                .or_else(|| args.named("label"))
                .or_else(|| args.at(0))
                .unwrap_or_default();
            let simple = matches!(kind, C4Kind::Person | C4Kind::System);
            let tech = if simple {
                args.named("techn")
            } else {
                args.at(2).or_else(|| args.named("techn"))
            };
            let desc = if simple {
                args.at(2).or_else(|| args.named("descr"))
            } else {
                args.at(3).or_else(|| args.named("descr"))
            };
            model.elements.push(C4Element {
                alias,
                label,
                kind,
                shape,
                external,
                tech,
                desc,
                boundary,
            });
        } else if is_boundary(name) {
            let alias = args
                .at(0)
                .unwrap_or_else(|| format!("b{}", model.boundaries.len()));
            let label = args
                .at(1)
                .or_else(|| args.named("label"))
                .or_else(|| args.at(0))
                .unwrap_or_default();
            let kind = args.at(2).or_else(|| args.named("type"));
            let index = model.boundaries.len();
            model.boundaries.push(C4Boundary {
                alias,
                label,
                kind,
                parent: boundary,
            });
            if opens {
                stack.push(index);
            } else {
                pending = Some(index);
            }
        } else if is_rel(name) {
            let a: Vec<String> = if name == "RelIndex" {
                args.positional.iter().skip(1).cloned().collect()
            } else {
                args.positional.clone()
            };
            let back = name.contains("_Back");
            let (from, to) = if back {
                (a.get(1), a.first())
            } else {
                (a.first(), a.get(1))
            };
            let (Some(from), Some(to)) =
                (from.filter(|s| !s.is_empty()), to.filter(|s| !s.is_empty()))
            else {
                continue;
            };
            let label = a.get(2).cloned().or_else(|| args.named("label"));
            let tech = a.get(3).cloned().or_else(|| args.named("techn"));
            model.rels.push(C4Rel {
                from: from.clone(),
                to: to.clone(),
                label,
                tech,
                bidirectional: name.starts_with("BiRel"),
            });
        } else if !is_ignored(name) {
            model.unknown.push(line.to_string());
        }
    }
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_boundaries_and_relationships() {
        let m = parse_c4(
            "C4Context\n  Person(a, \"A\", $tags=\"x\")\n  System_Ext(b, \"B\")\n  Rel_Back(a, b, \"back\")\n  BiRel(a, b, \"both\", \"https\")\n  Weird(a, b)\n  UpdateElementStyle(a, $bgColor=\"red\")",
        );
        assert_eq!(m.elements.len(), 2);
        assert!(m.elements[1].external);
        assert_eq!((m.rels[0].from.as_str(), m.rels[0].to.as_str()), ("b", "a"));
        assert!(m.rels[1].bidirectional);
        assert_eq!(m.rels[1].tech.as_deref(), Some("https"));
        assert_eq!(m.unknown, ["Weird(a, b)"]);
    }

    #[test]
    fn named_arguments_and_nested_boundaries() {
        let m = parse_c4(
            "C4Container\n  Container_Boundary(sa, \"Box\") {\n    Container(b, \"B\", $techn=\"Go\", $descr=\"d\")\n  }\n  Person(c, \"Bob's\", \"it's\")",
        );
        assert_eq!(m.elements[0].boundary, Some(0));
        assert_eq!(m.elements[0].tech.as_deref(), Some("Go"));
        assert_eq!(m.elements[0].desc.as_deref(), Some("d"));
        assert_eq!(m.elements[1].desc.as_deref(), Some("it's"));
        assert_eq!(m.elements[1].boundary, None);
    }
}

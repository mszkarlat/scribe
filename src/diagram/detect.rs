// Which kind of diagram a mermaid fence holds.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramType {
    Flowchart,
    State,
    Sequence,
    Class,
    Er,
    C4,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detected {
    pub kind: DiagramType,
    pub header: String,
    /// For C4: Context, Container, Component, Dynamic or Deployment.
    pub c4_kind: Option<String>,
}

/// The index of the first meaningful line: past blank lines, `%%` comments and a leading `---`
/// config block.
pub fn header_index(lines: &[&str]) -> Option<usize> {
    let mut i = 0;
    while i < lines.len() && lines[i].trim().is_empty() {
        i += 1;
    }
    if lines.get(i).map(|l| l.trim()) == Some("---") {
        i += 1;
        while i < lines.len() && lines[i].trim() != "---" {
            i += 1;
        }
        i += 1;
    }
    (i..lines.len()).find(|&n| {
        let t = lines[n].trim();
        !t.is_empty() && !t.starts_with("%%")
    })
}

/// The first meaningful line, trimmed.
fn header_line(source: &str) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    header_index(&lines)
        .map(|i| lines[i].trim().to_string())
        .unwrap_or_default()
}

pub fn detect_diagram(source: &str) -> Detected {
    let header = header_line(source);
    let word = header
        .split([' ', '\t', ':', ';'])
        .next()
        .unwrap_or("")
        .to_string();
    let c4 = word.strip_prefix("C4").filter(|k| {
        matches!(
            *k,
            "Context" | "Container" | "Component" | "Dynamic" | "Deployment"
        )
    });
    if let Some(kind) = c4 {
        return Detected {
            kind: DiagramType::C4,
            header: header.clone(),
            c4_kind: Some(kind.to_string()),
        };
    }
    let kind = match word.as_str() {
        "graph" | "flowchart" => DiagramType::Flowchart,
        "stateDiagram" | "stateDiagram-v2" => DiagramType::State,
        "sequenceDiagram" => DiagramType::Sequence,
        "classDiagram" => DiagramType::Class,
        "erDiagram" => DiagramType::Er,
        _ => DiagramType::Unknown,
    };
    Detected {
        kind,
        header,
        c4_kind: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_after_comments_and_config() {
        assert_eq!(
            detect_diagram("%% hi\n\nstateDiagram-v2\n").kind,
            DiagramType::State
        );
        assert_eq!(
            detect_diagram("---\ntitle: x\n---\nflowchart LR\n").kind,
            DiagramType::Flowchart
        );
        assert_eq!(
            detect_diagram("C4Container\n").c4_kind.as_deref(),
            Some("Container")
        );
        assert_eq!(detect_diagram("pie\n").kind, DiagramType::Unknown);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub name: String,
    pub height: Option<f64>,
    pub width: Option<f64>,
}

pub fn parse_guifont(s: &str) -> Vec<FontSpec> {
    split_elements(s)
        .iter()
        .map(|element| element.trim_start())
        .filter(|element| !element.is_empty() && *element != "*")
        .map(parse_element)
        .collect()
}

fn split_elements(s: &str) -> Vec<String> {
    let mut elements = vec![String::new()];
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&',') => {
                chars.next();
                elements.last_mut().unwrap().push(',');
            }
            ',' => elements.push(String::new()),
            _ => elements.last_mut().unwrap().push(c),
        }
    }
    elements
}

fn parse_element(element: &str) -> FontSpec {
    let mut parts = element.split(':');
    let mut spec = FontSpec {
        name: parts.next().unwrap_or_default().to_string(),
        height: None,
        width: None,
    };
    for option in parts {
        if let Some(n) = option.strip_prefix('h').and_then(|n| n.parse().ok()) {
            spec.height = Some(n);
        } else if let Some(n) = option.strip_prefix('w').and_then(|n| n.parse().ok()) {
            spec.width = Some(n);
        }
    }
    spec
}

pub fn grid_size(window: (f64, f64), cell: (f64, f64)) -> (u16, u16) {
    let count = |length: f64, cell: f64| (length / cell).floor().max(1.0) as u16;
    (count(window.0, cell.0), count(window.1, cell.1))
}

#![allow(unused_variables)]

#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub name: String,
    pub height: Option<f64>,
    pub width: Option<f64>,
}

pub fn parse_guifont(s: &str) -> Vec<FontSpec> {
    todo!()
}

pub fn grid_size(window: (f64, f64), cell: (f64, f64)) -> (u16, u16) {
    todo!()
}

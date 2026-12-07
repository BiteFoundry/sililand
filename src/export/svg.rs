use crate::scene::Scene;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SvgTheme {
    #[default]
    Dark,
    Light,
}

pub fn export_svg(_scene: &Scene, _theme: SvgTheme) -> String {
    String::new()
}

//! What's behind a component's content.

/// Whether a component is see-through glass or solid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    /// Solid, in the theme's color.
    #[default]
    Solid,
    /// See-through, blurring what's behind it, like Apple's glass.
    Glass,
}

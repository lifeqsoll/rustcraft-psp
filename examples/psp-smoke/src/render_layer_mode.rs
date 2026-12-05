#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RenderLayerMode {
    WorldOnly,
    UiOnly,
    Combined,
}

impl RenderLayerMode {
    pub(crate) const fn at(elapsed_micros: u64, period_micros: u64) -> Self {
        if period_micros == 0 {
            return Self::WorldOnly;
        }
        match (elapsed_micros / period_micros) % 3 {
            0 => Self::WorldOnly,
            1 => Self::UiOnly,
            _ => Self::Combined,
        }
    }

    pub(crate) const fn draws_world(self) -> bool {
        matches!(self, Self::WorldOnly | Self::Combined)
    }

    pub(crate) const fn draws_ui(self) -> bool {
        matches!(self, Self::UiOnly | Self::Combined)
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::WorldOnly => "world_only",
            Self::UiOnly => "ui_only",
            Self::Combined => "combined",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RenderLayerMode;

    const PERIOD: u64 = 6_000_000;

    #[test]
    fn cycles_world_only_ui_only_and_combined_in_order() {
        assert_eq!(RenderLayerMode::at(0, PERIOD), RenderLayerMode::WorldOnly);
        assert_eq!(
            RenderLayerMode::at(PERIOD - 1, PERIOD),
            RenderLayerMode::WorldOnly
        );
        assert_eq!(RenderLayerMode::at(PERIOD, PERIOD), RenderLayerMode::UiOnly);
        assert_eq!(
            RenderLayerMode::at(PERIOD * 2, PERIOD),
            RenderLayerMode::Combined
        );
        assert_eq!(
            RenderLayerMode::at(PERIOD * 3, PERIOD),
            RenderLayerMode::WorldOnly
        );
    }

    #[test]
    fn zero_period_is_handled_without_division_by_zero() {
        assert_eq!(RenderLayerMode::at(0, 0), RenderLayerMode::WorldOnly);
        assert_eq!(RenderLayerMode::at(1, 0), RenderLayerMode::WorldOnly);
    }

    #[test]
    fn selects_render_layers_for_each_mode() {
        assert!(RenderLayerMode::WorldOnly.draws_world());
        assert!(!RenderLayerMode::WorldOnly.draws_ui());
        assert_eq!(RenderLayerMode::WorldOnly.label(), "world_only");
        assert!(!RenderLayerMode::UiOnly.draws_world());
        assert!(RenderLayerMode::UiOnly.draws_ui());
        assert_eq!(RenderLayerMode::UiOnly.label(), "ui_only");
        assert!(RenderLayerMode::Combined.draws_world());
        assert!(RenderLayerMode::Combined.draws_ui());
        assert_eq!(RenderLayerMode::Combined.label(), "combined");
    }
}

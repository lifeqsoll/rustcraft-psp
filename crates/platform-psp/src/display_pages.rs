pub(crate) struct DisplayPages {
    draw: u32,
    displayed: u32,
    pending: bool,
}

impl DisplayPages {
    pub(crate) const fn new(draw: u32, displayed: u32) -> Self {
        Self {
            draw,
            displayed,
            pending: false,
        }
    }

    pub(crate) const fn draw(&self) -> u32 {
        self.draw
    }

    #[cfg(feature = "framebuffer-snapshot")]
    pub(crate) const fn displayed(&self) -> u32 {
        self.displayed
    }

    pub(crate) fn queued(&mut self) {
        debug_assert!(!self.pending);
        self.pending = true;
    }

    pub(crate) fn wait_for_pending<E>(
        &mut self,
        wait_vblank: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        if self.pending {
            wait_vblank()?;
            core::mem::swap(&mut self.draw, &mut self.displayed);
            self.pending = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_wait_keeps_flip_pending_until_the_next_successful_vblank() {
        let mut pages = DisplayPages::new(0, 0x44000);
        pages.queued();
        assert_eq!(pages.wait_for_pending(|| Err(-1)), Err(-1));
        assert_eq!(pages.wait_for_pending(|| Err(-2)), Err(-2));
        assert_eq!(pages.wait_for_pending(|| Ok::<_, i32>(())), Ok(()));
        assert_eq!(pages.draw(), 0x44000);
        pages
            .wait_for_pending::<i32>(|| panic!("no pending flip"))
            .unwrap();
        assert_eq!(pages.draw(), 0x44000);
        pages.queued();
        pages.wait_for_pending(|| Ok::<_, i32>(())).unwrap();
        assert_eq!(pages.draw(), 0);
    }
}

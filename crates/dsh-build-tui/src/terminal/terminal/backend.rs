use super::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::Size;

impl<B: Backend> Terminal<B> {
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    pub const fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn size(&self) -> Result<Size, B::Error> {
        self.backend.size()
    }
}

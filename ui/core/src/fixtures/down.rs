impl super::Fake {
    pub fn set_api_down(&self, down: bool) {
        self.server.set_down(down);
    }
}

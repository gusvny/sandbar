use super::*;

impl Shell {
    pub fn after_effect(&mut self, effect: &Effect, cx: &mut Context<Self>) -> bool {
        if let Effect::UploadAttachment(session, _, name, _, data) = effect {
            self.decode_paste(&crate::state::session_key(&self.state, session), name, data, cx);
        }
        if let Effect::SaveFileAs(path, name) = effect {
            self.save_file_as(PathBuf::from(path), name, cx);
            return true;
        }
        false
    }

    pub fn save_file_as(&mut self, source: PathBuf, name: &str, cx: &mut Context<Self>) {
        #[cfg(feature = "ui-tests")]
        {
            let _ = (source, name, cx);
            return;
        }
        #[cfg(not(feature = "ui-tests"))]
        {
            let title = crate::strings::t("file.save_title").to_owned();
            let Some(target) = crate::ui::files_mac::save_as(&source, name, &title) else { return };
            let text = match crate::ui::files_mac::copy_to(&source, &target) {
                Ok(_) => crate::strings::tf("file.saved", &[("path", &target.to_string_lossy())]),
                Err(e) => crate::strings::tf("file.not_saved", &[("path", &target.to_string_lossy()), ("error", &e.to_string())]),
            };
            self.state.notice = Some(Notice { text });
            cx.notify();
        }
    }
}

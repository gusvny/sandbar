use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::pictures::device_height;

pub const FILE_HEIGHT: u32 = 480;

pub fn file_key(project: &str, repo: &str) -> String {
    format!("file:{project}/{repo}")
}

impl Shell {
    pub fn hooks(&mut self, action: &Msg, cx: &mut Context<Self>) {
        if let Msg::AttachmentUploaded(session, name, Ok(u)) = action {
            self.pictures.rekey(&crate::state::session_key(&self.state, session), name, &u.id);
        }
        if let Msg::PictureRead(session, picture, result) = action {
            let chat = crate::state::session_key(&self.state, session);
            self.picture_read(&chat, picture, result.clone(), cx);
        }
        if let Msg::FilePictureRead(project, repo, path, result) = action {
            self.file_picture_read(project, repo, path, result.clone(), cx);
        }
        if let Msg::OpenPicture(PictureSource::Attachment { chat, id, .. }) = action {
            self.pictures.reading(chat, id, BTreeSet::from([crate::pictures::VIEW_HEIGHT]));
        }
        if let Msg::CopyPath(path) = action {
            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            self.copied_path = Some((path.clone(), now_ms()));
        }
    }

    pub fn picture(&mut self, chat: &str, picture: &str, height: u32) -> Option<Arc<RenderImage>> {
        self.pictures.get(chat, picture, height)
    }

    pub fn decode_paste(&mut self, chat: &str, name: &str, data: &[u8], cx: &mut Context<Self>) {
        self.decode_at(chat, name, data.to_vec(), BTreeSet::from([crate::pictures::CHIP_HEIGHT, crate::pictures::BUBBLE_HEIGHT]), cx);
    }

    pub fn pictures_frame_end(&mut self, cx: &mut Context<Self>) -> Vec<Arc<RenderImage>> {
        let shown = self.state.chat_key(&self.selected_id());
        let empty = ChatState::default();
        let mut still_drawn = shown.as_ref().map(|k| crate::pictures::referenced(self.state.chat.get(k).unwrap_or(&empty))).unwrap_or_default();
        if let Some(Sheet::Picture { source: PictureSource::Attachment { chat, id, .. }, .. }) = &self.state.sheet {
            if shown.as_deref() == Some(chat.as_str()) {
                still_drawn.insert(id.clone());
            }
        }
        let mut gone = self.pictures.thin(shown.as_deref(), &still_drawn);
        gone.extend(self.pictures.over(&still_drawn));
        gone.extend(self.pictures.take_released());
        self.read_pictures(shown.as_deref(), cx);
        gone
    }

    pub fn pictures_release(&mut self, cx: &mut Context<Self>) -> Canvas<()> {
        let gone = self.pictures_frame_end(cx);
        canvas(|_, _, _| (), move |_, _, window, _| gone.iter().for_each(|image| drop(window.drop_image(image.clone())))).absolute().size_0()
    }

    fn read_pictures(&mut self, shown: Option<&str>, cx: &mut Context<Self>) {
        let Some(chat) = shown else { return };
        let ids: Vec<String> = self
            .state
            .chat
            .get(chat)
            .map(|c| c.items.iter().filter_map(|item| match item { ChatItem::Assistant { parts, .. } => Some(assistant_files(parts).filter(|f| f.is_picture()).map(|f| f.id.clone()).collect::<Vec<_>>()), _ => None }).flatten().collect())
            .unwrap_or_default();
        for id in &ids {
            self.pictures.drawn(chat, id, crate::pictures::BUBBLE_HEIGHT);
        }
        self.decode_pictures(chat, cx);
    }

    fn decode_pictures(&mut self, chat: &str, cx: &mut Context<Self>) {
        let asked = self.pictures.take_asked();
        if asked.is_empty() {
            return;
        }
        let Some(session) = self.state.chat.get(chat).and_then(|c| c.session_id.clone()) else { return };
        for ((chat_of, picture), heights) in asked {
            if chat_of != chat {
                continue;
            }
            self.pictures.reading(&chat_of, &picture, heights);
            let client = self.client.clone();
            let cfg = self.state.cfg.clone();
            let cfg_path = self.cfg_path.clone();
            let session = session.clone();
            cx.spawn(async move |this, cx| {
                let answer = cx.background_executor().spawn(async move { perform(&Effect::ReadPicture(session, picture.clone()), &client, &cfg_path, &cfg, &mut |_| {}) }).await;
                this.update(cx, |app, cx| match answer {
                    Msg::PictureRead(session, picture, result) => app.picture_read(&crate::state::session_key(&app.state, &session), &picture, result, cx),
                    _ => {}
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn picture_read(&mut self, chat: &str, picture: &str, result: Result<crate::attach::Picture, crate::api::ApiError>, cx: &mut Context<Self>) {
        let heights = self.pictures.wanted(chat, picture);
        match result {
            Ok(read) => {
                if heights.is_empty() || self.state.chat_key(&self.selected_id()).as_deref() != Some(chat) {
                    return;
                }
                self.pictures.reading(chat, picture, heights.clone());
                self.decode_at(chat, picture, read.data, heights, cx);
            }
            Err(_) => self.pictures.not_readable(chat, picture),
        }
    }

    pub fn file_picture_read(&mut self, project: &str, repo: &str, path: &str, result: Result<crate::attach::Picture, crate::api::ApiError>, cx: &mut Context<Self>) {
        let key = file_key(project, repo);
        match result {
            Ok(read) => {
                let heights = self.pictures.wanted(&key, path);
                if heights.is_empty() {
                    self.file_data.insert((key, path.to_owned()), read.data);
                } else {
                    self.pictures.reading(&key, path, heights.clone());
                    self.decode_at(&key, path, read.data, heights, cx);
                }
            }
            Err(_) => {
                self.pictures.wanted(&key, path);
                self.pictures.not_readable(&key, path);
            }
        }
    }

    pub fn file_picture(&mut self, project: &str, repo: &str, path: &str, height: u32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let key = file_key(project, repo);
        let held = self.pictures.get(&key, path, height);
        self.decode_file_pictures(project, repo, &key, cx);
        held
    }

    fn decode_file_pictures(&mut self, project: &str, repo: &str, key: &str, cx: &mut Context<Self>) {
        let asked = self.pictures.take_asked();
        if asked.is_empty() {
            return;
        }
        for ((chat_of, picture), heights) in asked {
            if chat_of != key {
                continue;
            }
            self.pictures.reading(&chat_of, &picture, heights.clone());
            match self.file_data.remove(&(chat_of.clone(), picture.clone())) {
                Some(data) => self.decode_at(&chat_of, &picture, data, heights, cx),
                None => {
                    let (client, cfg, cfg_path) = (self.client.clone(), self.state.cfg.clone(), self.cfg_path.clone());
                    let (project, repo, path) = (project.to_owned(), repo.to_owned(), picture.clone());
                    cx.spawn(async move |this, cx| {
                        let answer = cx.background_executor().spawn(async move { perform(&Effect::ReadFilePicture(project, repo, path.clone()), &client, &cfg_path, &cfg, &mut |_| {}) }).await;
                        this.update(cx, |app, cx| match answer {
                            Msg::FilePictureRead(project, repo, path, result) => {
                                app.file_picture_read(&project, &repo, &path, result, cx);
                                cx.notify();
                            }
                            _ => {}
                        })
                        .ok();
                    })
                    .detach();
                }
            }
        }
    }

    fn decode_at(&mut self, chat: &str, picture: &str, data: Vec<u8>, heights: BTreeSet<u32>, cx: &mut Context<Self>) {
        let scale = self.pictures.scale();
        let (chat, picture) = (chat.to_owned(), picture.to_owned());
        cx.spawn(async move |this, cx| {
            let frames = cx.background_executor().spawn(async move {
                heights.into_iter().filter_map(|height| Some((height, crate::pictures::thumbnail(&data, device_height(height, scale))?))).collect::<Vec<_>>()
            }).await;
            this.update(cx, |app, cx| {
                app.pictures.landed(&chat, &picture);
                if frames.is_empty() {
                    app.pictures.not_readable(&chat, &picture);
                    return;
                }
                for (height, frame) in frames {
                    let bytes = crate::pictures::bytes_of(&frame);
                    app.pictures.keep(&chat, &picture, height, Arc::new(RenderImage::new([frame])), bytes);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

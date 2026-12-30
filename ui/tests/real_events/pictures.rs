const CHIP: u32 = sandbar_ui::pictures::CHIP_HEIGHT;
const BUBBLE: u32 = sandbar_ui::pictures::BUBBLE_HEIGHT;

fn orca_bytes() -> Vec<u8> {
    include_bytes!("../../core/tests/fixtures/orca.png").to_vec()
}

fn copy_of(h: &mut Harness, height: u32) -> (u32, u32) {
    let scale = h.read(|s| s.pictures.scale());
    let (w, h) = sandbar_ui::pictures::fit_size(400, 300, sandbar_ui::pictures::device_height(height, scale));
    (w, h)
}

#[gpui::test]
fn a_pasted_picture_is_decoded_at_the_height_it_is_drawn_at_never_at_its_own_size(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "picture-size", W, H);
    open_session(&mut h, "s-kelp");
    assert_eq!(sandbar_ui::attach::dimensions(&orca_bytes()), Some((400, 300)));
    let shot = paste_screenshot(&mut h);
    h.pump();
    let (chip, bubble) = (copy_of(&mut h, CHIP), copy_of(&mut h, BUBBLE));
    assert_eq!((chip.0 * chip.1, bubble.0 * bubble.1), (85 * 64, 256 * 192), "the window is a 2x display: the copies are decoded at its device pixels");
    h.read(|s| {
        assert_eq!(s.pictures.size_of("s-kelp", &shot, CHIP), Some(chip), "the chip's copy: a 400 x 300 picture drawn 32 px tall");
        assert_eq!(s.pictures.size_of("s-kelp", &shot, BUBBLE), Some(bubble), "the bubble's copy: the same picture drawn 96 px tall");
        assert_eq!(s.pictures.bytes_held(), ((chip.0 * chip.1 + bubble.0 * bubble.1) * 4) as usize, "the bytes held are the copies', not the picture's {}", 400 * 300 * 4);
    });
    h.click("chat-box");
    h.type_text("look at this");
    enter_at_once(&mut h);
    h.pump();
    h.read(|s| {
        assert_eq!(s.pictures.keys(), vec![("s-kelp".to_owned(), shot.clone(), CHIP), ("s-kelp".to_owned(), shot.clone(), BUBBLE)], "the sent message's bubble draws the copy kept under the server's id");
    });
}

#[gpui::test]
fn a_picture_dropped_from_a_chat_that_went_off_screen_is_read_back_when_the_chat_returns_and_nothing_is_uploaded_again(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "picture-read-back", W, H);
    open_session(&mut h, "s-kelp");
    let shot = paste_screenshot(&mut h);
    let bubble = copy_of(&mut h, BUBBLE);
    h.click("chat-box");
    h.type_text("look at this");
    enter_at_once(&mut h);
    h.pump();
    h.read(|s| assert_eq!(s.pictures.size_of("s-kelp", &shot, BUBBLE), Some(bubble)));
    let uploads = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r.starts_with("POST /v1/sessions/s-kelp/attachments")).count();
    assert_eq!(uploads(&mut h), 1);

    open_session(&mut h, "s-manta");
    h.pump();
    h.read(|s| assert!(s.pictures.is_empty(), "a chat that is not on screen keeps no decoded picture: {:?}", s.pictures.keys()));

    h.fake.set_messages("s-kelp", vec![json!({"id": 900, "at": "2026-01-02T10:00:00Z", "role": "user", "text": "look at this", "attachments": [shot.clone()]})]);
    open_session(&mut h, "s-kelp");
    h.pump();
    let requests = h.fake.requests();
    assert!(requests.contains(&format!("GET /v1/sessions/s-kelp/attachments/{shot}")), "the picture is read back from the session, not uploaded again: {requests:#?}");
    assert_eq!(uploads(&mut h), 1, "nothing is uploaded again");
    h.read(|s| assert_eq!(s.pictures.size_of("s-kelp", &shot, BUBBLE), Some(bubble), "the row's picture is back"));
}

#[gpui::test]
fn the_pictures_on_screen_stay_under_the_budget_and_the_least_recently_shown_goes_first(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "picture-budget", W, H);
    open_session(&mut h, "s-kelp");
    let (chip, bubble) = (copy_of(&mut h, CHIP), copy_of(&mut h, BUBBLE));
    let (chip, bubble) = ((chip.0 * chip.1 * 4) as usize, (bubble.0 * bubble.1 * 4) as usize);
    let cap = chip * 2 + bubble;
    h.set_picture_budget(cap);
    h.dispatch(Msg::PasteImage("harbor".into(), "pasted-1.png".into(), "image/png".into(), orca_bytes()));
    h.dispatch(Msg::PasteImage("harbor".into(), "pasted-2.png".into(), "image/png".into(), orca_bytes()));
    h.pump();
    h.read(|s| {
        assert_eq!(s.pictures.bytes_held(), cap, "two chips and one bubble fit; the bubble nothing has drawn yet went first");
        assert_eq!(s.pictures.len(), 3);
        let scale = s.pictures.scale();
        let chip = sandbar_ui::pictures::fit_size(400, 300, sandbar_ui::pictures::device_height(CHIP, scale));
        let bubble = sandbar_ui::pictures::fit_size(400, 300, sandbar_ui::pictures::device_height(BUBBLE, scale));
        assert_eq!(s.pictures.size_of("s-kelp", "pasted-1.png", CHIP), Some(chip), "the first chip is still drawn");
        assert_eq!(s.pictures.size_of("s-kelp", "pasted-1.png", BUBBLE), None, "the copy shown least recently is the one that went");
        assert_eq!(s.pictures.size_of("s-kelp", "pasted-2.png", CHIP), Some(chip));
        assert_eq!(s.pictures.size_of("s-kelp", "pasted-2.png", BUBBLE), Some(bubble));
    });
}

fn reads_of(h: &mut Harness, shot: &str) -> usize {
    h.fake.requests().into_iter().filter(|r| r.starts_with(&format!("GET /v1/sessions/s-kelp/attachments/{shot}"))).count()
}

fn sent_with(h: &mut Harness, text: &str) {
    h.click("chat-box");
    h.type_text(text);
    enter_at_once(h);
    h.pump();
}

#[gpui::test]
fn a_picture_that_will_not_decode_is_read_once_and_then_left_alone(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "picture-undecodable", W, H);
    open_session(&mut h, "s-kelp");
    let mut broken = orca_bytes();
    broken.truncate(120);
    assert_eq!(sandbar_ui::attach::dimensions(&broken), Some((400, 300)), "the paste path takes it: its header is whole");
    h.dispatch(Msg::PasteImage("harbor".into(), "broken.png".into(), "image/png".into(), broken));
    let shot = h.read(|s| match s.state.chat("harbor").attachments.items.as_slice() {
        [sandbar_ui::attach::Attachment::Ready { id, .. }] => id.clone(),
        other => panic!("the paste is uploaded and ready to go with the words: {other:?}"),
    });
    h.pump();
    let chip_reads = reads_of(&mut h, &shot);
    assert!(chip_reads >= 1, "the chip's copy is read once: {:?}", h.fake.requests());
    sent_with(&mut h, "look at this");
    let settled = reads_of(&mut h, &shot);
    assert_eq!(settled, chip_reads, "the row does not ask again: the picture is known not to decode, whatever its height");
    h.pump();
    h.pump();
    h.pump();
    assert_eq!(reads_of(&mut h, &shot), settled, "a picture that will not decode is not read again on every frame");
    h.read(|s| {
        assert!(s.pictures.is_empty(), "nothing is kept of it: {:?}", s.pictures.keys());
        assert_eq!(s.state.chat("harbor").items.iter().filter(|item| matches!(item, sandbar_ui::state::ChatItem::User { attachments, .. } if attachments.contains(&shot))).count(), 1, "the row is there, with its name");
    });
}

#[gpui::test]
fn a_picture_the_budget_lets_go_of_while_its_row_is_on_screen_is_not_read_again_on_every_frame(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "picture-evicted-while-drawn", W, H);
    open_session(&mut h, "s-kelp");
    let shot = paste_screenshot(&mut h);
    let bubble = copy_of(&mut h, BUBBLE);
    sent_with(&mut h, "look at this");
    h.read(|s| assert_eq!(s.pictures.size_of("s-kelp", &shot, BUBBLE), Some(bubble), "the row's copy is held"));
    let before = reads_of(&mut h, &shot);

    h.set_picture_budget(1);
    h.pump();
    let once = reads_of(&mut h, &shot);
    assert_eq!(once, before + 1, "the row asks for it once more when the budget has let go of it");
    h.pump();
    h.pump();
    assert_eq!(reads_of(&mut h, &shot), once, "not again on every frame while the row stays on screen");
    h.read(|s| assert!(s.pictures.is_empty(), "the cap holds: {:?}", s.pictures.keys()));

    open_session(&mut h, "s-manta");
    h.pump();
    open_session(&mut h, "s-kelp");
    h.pump();
    let back = reads_of(&mut h, &shot);
    assert_eq!(back, once + 1, "off the screen and back, it is read as any picture the window lacks");
    h.pump();
    h.pump();
    assert_eq!(reads_of(&mut h, &shot), back, "and then left alone again");
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in bytes {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let mut checked = kind.to_vec();
    checked.extend_from_slice(data);
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(&checked);
    png.extend_from_slice(&crc32(&checked).to_be_bytes());
}

fn white_png(width: u32, height: u32) -> Vec<u8> {
    let row = 1 + (width as usize).div_ceil(8);
    let mut raw = vec![0xFFu8; row * height as usize];
    let spare = (8 - width % 8) % 8;
    for y in 0..height as usize {
        raw[y * row] = 0;
        if row > 1 {
            raw[y * row + row - 1] = if spare == 0 { 0xFF } else { (0xFFu32 << spare) as u8 };
        }
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = width.to_be_bytes().to_vec();
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[1, 0, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &header);
    png_chunk(&mut png, b"IDAT", &z);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

fn seeded(fake: &sandbar_ui_core::fixtures::Fake, session: &str, rows: usize, per_row: usize, png: &[u8]) {
    let client = sandbar_ui_core::api::Client::new(fake.api());
    let messages = (0..rows)
        .map(|r| {
            let attachments = (0..per_row).map(|p| client.upload_attachment(session, &format!("shot-{r}-{p}.png"), "image/png", png).expect("the server takes the picture").id).collect::<Vec<_>>();
            json!({"id": r + 1, "at": "2026-01-02T10:00:00Z", "role": "user", "text": "", "attachments": attachments})
        })
        .collect();
    fake.set_messages(session, messages);
}

#[gpui::test]
fn a_chat_that_already_holds_pictures_on_its_server_shows_them_read_never_uploaded(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "picture-seeded", W, H);
    let shot = white_png(1170, 2532);
    assert_eq!(sandbar_ui::attach::dimensions(&shot), Some((1170, 2532)), "the picture is a PNG of a phone screenshot's size");
    seeded(&h.fake, "s-kelp", 2, 2, &shot);
    open_session(&mut h, "s-kelp");
    h.pump();
    h.read(|s| {
        let bubble = sandbar_ui::pictures::fit_size(1170, 2532, sandbar_ui::pictures::device_height(BUBBLE, s.pictures.scale()));
        assert_eq!(bubble, (89, 192), "the window is a 2x display: the copy is decoded at its device pixels");
        assert_eq!(s.pictures.len(), 4, "two rows of two: the rows' copies and nothing else, {:?}", s.pictures.keys());
        for (chat, picture, height) in s.pictures.keys() {
            assert!(chat == "s-kelp" && height == BUBBLE, "{chat} {picture} {height}");
            assert_eq!(s.pictures.size_of(&chat, &picture, height), Some(bubble));
        }
        assert_eq!(s.pictures.bytes_held(), 4 * 89 * 192 * 4, "the bytes held are the copies', not the pictures' {}", 4 * 1170 * 2532 * 4);
    });
    let requests = h.fake.requests();
    assert_eq!(requests.iter().filter(|r| r.starts_with("GET /v1/sessions/s-kelp/attachments/")).count(), 4, "each picture is read once: it stays in flight from the ask until its copies land, whatever frames are drawn in between: {requests:#?}");
    assert_eq!(requests.iter().filter(|r| r.starts_with("POST /v1/sessions/s-kelp/attachments")).count(), 4, "the four uploads are the seed's own; the window uploads nothing");
}

fn footprint_lines(pid: u32) -> Vec<String> {
    match std::process::Command::new("/usr/bin/footprint").args(["-p", &pid.to_string()]).output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout).lines().chain(String::from_utf8_lossy(&out.stderr).lines()).filter(|l| ["footprint", "IOSurface", "IOAccelerator", "MALLOC"].iter().any(|k| l.contains(k))).map(str::to_owned).collect(),
        Err(e) => vec![format!("footprint could not be run from here: {e}")],
    }
}

#[test]
#[ignore = "the host's to run: it opens the real front-end on chats seeded with phone-sized screenshots and waits for the window to close"]
fn the_footprint_of_the_real_front_end_on_chats_holding_many_screenshots() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let (chats, rows, per_row, shot) = (["s-fin", "s-kelp", "s-manta", "s-orca"], 6usize, 6usize, white_png(1170, 2532));
    let fake = sandbar_ui_core::fixtures::Fake::start();
    for chat in chats {
        seeded(&fake, chat, rows, per_row, &shot);
    }
    let home = std::env::temp_dir().join(format!("sandbar-footprint-{}", std::process::id()));
    std::fs::create_dir_all(&home).expect("the scratch home");
    let bin = std::env::var_os("SANDBAR_UI_BIN").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_BIN_EXE_sandbar-ui")));
    let mut front_end = Command::new(bin)
        .args(["--api", &fake.api(), "--window-size", "1512x982", "--project", "harbor", "--session", chats[0]])
        .env("SANDBAR_HOME", &home)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start sandbar-ui");
    std::thread::sleep(Duration::from_secs(8));
    if let Some(status) = front_end.try_wait().expect("the front-end's state") {
        panic!("sandbar-ui ended at once ({status}): a host with a graphics device keeps the window open, this one does not");
    }
    let pid = front_end.id();
    println!("front-end pid {pid} on {}: {} chats x {rows} rows x {per_row} pictures of 1170x2532, {} on screen per chat; {} bytes of BGRA per picture, about twice that with its atlas tile", chats[0], chats.len(), rows * per_row, 89 * 192 * 4);
    println!("open the other chats in its window; a sample every minute follows, each one also from: footprint -p {pid}");
    let (began, mut next, until) = (Instant::now(), Instant::now() + Duration::from_secs(25), Instant::now() + Duration::from_secs(60 * 60));
    loop {
        match front_end.try_wait().expect("the front-end's state") {
            Some(status) => {
                println!("the front-end ended: {status}");
                break;
            }
            None if Instant::now() > until => {
                let _ = front_end.kill();
                let _ = front_end.wait();
                println!("the front-end was stopped after an hour");
                break;
            }
            None => {
                std::thread::sleep(Duration::from_secs(1));
                if Instant::now() >= next {
                    println!("--- {} s in", began.elapsed().as_secs());
                    for line in footprint_lines(pid) {
                        println!("{line}");
                    }
                    next += Duration::from_secs(60);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}

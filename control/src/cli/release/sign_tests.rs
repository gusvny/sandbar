use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use super::sign::*;

fn sequencing() -> MutexGuard<'static, ()> {
    static SEQUENCED: Mutex<()> = Mutex::new(());
    SEQUENCED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).permissions().mode() & 0o777
}

fn said(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn security(s: &Signing, args: &[&str]) -> String {
    s.security(args, "security").unwrap_or_else(|e| panic!("security {args:?}: {e:#}"))
}

const OWN_ENTRIES: [&str; 4] = ["home", "local.keychain-db", "local.keychain-db.password", "lock"];

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let lock_files = names.iter().filter(|name| name.starts_with(".fl")).count();
    assert!(lock_files <= 1, "securityd keeps one lock file beside the keychain: {names:?}");
    names.retain(|name| !name.starts_with(".fl"));
    names
}

fn keychain_text(s: &Signing) -> String {
    s.keychain().to_string_lossy().into_owned()
}

fn quoted(s: &Signing) -> String {
    format!("\"{}\"", s.keychain().display())
}

pub(super) fn shared_identity() -> &'static Identity {
    static SHARED: OnceLock<Identity> = OnceLock::new();
    SHARED.get_or_init(|| {
        let _sequential = sequencing();
        ensure_identity(&Signing::at(crate::test_dir("signing-shared"))).expect("the shared identity")
    })
}

pub(super) fn another_identity(tag: &str) -> Identity {
    let _sequential = sequencing();
    ensure_identity(&Signing::at(crate::test_dir(tag))).expect("another identity")
}

pub(super) fn sealed_signing(tag: &str) -> Signing {
    let dir = crate::test_dir(tag);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    Signing::at(dir.join(SIGNING_DIR))
}

#[test]
fn identities_are_read_from_what_security_lists_once_a_certificate() {
    let s = Signing::at(PathBuf::from("/nowhere"));
    let said = "  1) FEFEC17997FD8D8ED4665351275D3ADF189774F6 \"sandbar-local\"\n     1 valid identities found\n  2) FEFEC17997FD8D8ED4665351275D3ADF189774F6 \"sandbar-local\"\n     2 valid identities found\n  3) not-a-hash \"other\"\n";
    let found = parse_identities(said, &s.keychain(), &s);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].name.as_str(), found[0].sha1.as_str()), (IDENTITY_NAME, "FEFEC17997FD8D8ED4665351275D3ADF189774F6"));
    assert_eq!(found[0].signing, s);
}

#[cfg(target_os = "macos")]
#[test]
fn the_identity_is_made_once_in_a_keychain_of_sandbar_s_own_and_found_afterwards() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-made"));
    let first = ensure_identity(&s).unwrap();
    assert_eq!(first.made, Made::Created);
    assert_eq!(first.notice().as_deref(), Some(format!("made the code-signing identity {IDENTITY_NAME} in {}", s.keychain().display()).as_str()));
    assert_eq!((first.name.as_str(), first.sha1.len()), (IDENTITY_NAME, 40));
    assert_eq!((first.keychain.as_path(), first.signing.root.as_path()), (s.keychain().as_path(), s.root.as_path()));
    assert_eq!(mode(&s.root), 0o700, "the signing directory is for this user alone");
    assert_eq!(mode(&s.keychain()), 0o600, "so is the keychain");
    assert_eq!(mode(&s.unlock_file()), 0o600, "and the password that opens it");
    let secret = std::fs::read_to_string(s.unlock_file()).unwrap();
    assert_eq!(secret.len(), 32, "the password is generated, not a fixed word");
    assert_eq!(entries(&s.root), OWN_ENTRIES, "nothing of the private key is left on disk");
    assert!(s.home().join("Library/Preferences/com.apple.security.plist").is_file(), "the private home holds the keychain list codesign searches");
    assert_eq!(security(&s, &["list-keychains", "-d", "user"]).trim(), quoted(&s), "the list names sandbar's keychain and nothing else");
    let default = s.security(&["default-keychain", "-d", "user"], "default").unwrap_err().to_string();
    assert!(default.contains("A default keychain could not be found"), "no default keychain: the login keychain is never asked: {default}");

    let second = ensure_identity(&s).unwrap();
    assert_eq!((second.made.clone(), second.sha1.clone(), second.notice()), (Made::Found, first.sha1.clone(), None));
    s.security(&["unlock-keychain", "-p", &secret, &keychain_text(&s)], "unlock").expect("the stored password opens the keychain");
    lock(&s);
}

#[cfg(target_os = "macos")]
#[test]
fn the_identity_is_a_self_signed_code_signing_certificate() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-certificate"));
    let identity = ensure_identity(&s).unwrap();
    let pem = security(&s, &["find-certificate", "-c", IDENTITY_NAME, "-p", &keychain_text(&s)]);
    let pem_file = crate::test_dir("signing-certificate-pem");
    std::fs::write(&pem_file, pem.as_bytes()).unwrap();
    let text = said(&s.command("openssl").args(["x509", "-in"]).arg(&pem_file).args(["-noout", "-subject", "-text"]).output().unwrap());
    let _ = std::fs::remove_file(&pem_file);
    assert!(text.contains("Subject: CN=sandbar-local"), "{text}");
    assert!(text.contains("Code Signing"), "extendedKeyUsage is codeSigning: {text}");
    assert!(text.contains("Digital Signature"), "{text}");
    assert!(text.contains("Issuer: CN=sandbar-local"), "self-signed: {text}");
    assert_eq!(identity.name, IDENTITY_NAME);
    assert_eq!(entries(&s.root), OWN_ENTRIES, "the directory the key was made in is removed after the import");
}

#[cfg(target_os = "macos")]
#[test]
fn without_a_writable_signing_directory_the_identity_is_refused_with_the_manual_steps() {
    let sealed = sealed_signing("signing-sealed");
    let e = ensure_identity(&sealed).unwrap_err().to_string();
    assert!(e.contains("Sandbar.app is not signed") && e.contains(sealed.root.display().to_string().as_str()), "{e}");
    for step in ["security list-keychains", "rm -rf", "sandbar release shortcut", "sandbar release use <version>"] {
        assert!(e.contains(step), "the one-time manual steps name {step}: {e}");
    }
    assert!(!e.contains("Always Allow") && !e.contains("login keychain"), "nothing is asked of the login keychain: {e}");
    assert_eq!(existing_identity(&sealed).unwrap(), None, "and nothing is made to find");
}

#[cfg(target_os = "macos")]
#[test]
fn a_keychain_whose_password_is_gone_is_made_afresh_with_a_notice() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-regenerated"));
    let first = ensure_identity(&s).unwrap();
    std::fs::remove_file(s.unlock_file()).unwrap();
    let second = ensure_identity(&s).unwrap();
    assert_eq!(second.made, Made::Replaced("its password file is gone".to_owned()));
    assert!(second.notice().as_deref().is_some_and(|notice| notice.contains("macOS asks its privacy questions once more")));
    assert_ne!(second.sha1, first.sha1);

    std::fs::write(s.unlock_file(), "not-the-password").unwrap();
    let third = ensure_identity(&s).unwrap();
    assert_eq!(third.made, Made::Replaced("its password no longer opens it".to_owned()));
    assert_ne!(third.sha1, second.sha1, "a keychain made afresh holds a new certificate");
    assert_eq!(ensure_identity(&s).unwrap().made, Made::Found, "and then it is simply found");
}

#[cfg(target_os = "macos")]
#[test]
fn an_identity_deleted_from_the_keychain_is_imported_afresh() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-imported-again"));
    let first = ensure_identity(&s).unwrap();
    security(&s, &["delete-certificate", "-c", IDENTITY_NAME, &keychain_text(&s)]);
    assert_eq!(find_identity(&s).unwrap(), None);
    let second = ensure_identity(&s).unwrap();
    assert_eq!(second.made, Made::Replaced(format!("its identity {IDENTITY_NAME} is gone")));
    assert_ne!(second.sha1, first.sha1);
    assert_eq!(entries(&s.root), OWN_ENTRIES);
}

#[cfg(target_os = "macos")]
#[test]
fn the_private_home_s_keychain_list_is_restored_when_it_is_lost() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-list-restored"));
    let identity = ensure_identity(&s).unwrap();
    std::fs::remove_file(s.home().join("Library/Preferences/com.apple.security.plist")).unwrap();
    let again = ensure_identity(&s).unwrap();
    assert_eq!((again.sha1, again.made), (identity.sha1, Made::Found), "losing the list changes nothing about the identity");
    assert_eq!(security(&s, &["list-keychains", "-d", "user"]).trim(), quoted(&s));
}

#[cfg(target_os = "macos")]
#[test]
fn an_existing_identity_is_found_without_making_anything() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-existing"));
    assert_eq!(existing_identity(&s).unwrap(), None, "no keychain, no identity");
    assert!(!s.root.exists(), "and nothing was made");
    let identity = ensure_identity(&s).unwrap();
    let found = existing_identity(&s).unwrap().unwrap();
    assert_eq!((found.sha1, found.made), (identity.sha1, Made::Found));
}

#[cfg(target_os = "macos")]
#[test]
fn a_keychain_list_that_names_another_keychain_is_left_alone() {
    let _sequential = sequencing();
    let s = Signing::at(crate::test_dir("signing-foreign-list"));
    prepare(&s).unwrap();
    let foreign = s.home().join("Library/Keychains/foreign.keychain-db");
    let path = foreign.to_string_lossy().into_owned();
    security(&s, &["list-keychains", "-d", "user", "-s", &path]);
    let e = ensure_identity(&s).unwrap_err().to_string();
    assert!(e.contains("lists keychains sandbar did not make"), "{e}");
    assert_eq!(security(&s, &["list-keychains", "-d", "user"]).trim(), format!("\"{}\"", foreign.display()), "the list was not touched");
    assert!(!s.keychain().exists() && !s.unlock_file().exists(), "and no keychain was made");
}

#[cfg(target_os = "macos")]
#[test]
fn a_tool_that_does_not_finish_is_stopped_and_named() {
    let mut cmd = Command::new("/bin/sleep");
    cmd.arg("5");
    let e = run(&mut cmd, "a slow tool", Duration::from_millis(300)).unwrap_err().to_string();
    assert!(e.contains("a slow tool did not finish within 0 s"), "{e}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_failing_codesign_is_refused_with_the_manual_steps() {
    let identity = shared_identity();
    let bundle = crate::test_dir("signing-codesign-fails");
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::fs::write(bundle.join("Contents/MacOS/sandbar"), std::fs::read("/usr/bin/true").unwrap()).unwrap();
    let mut broken = identity.signing.clone();
    broken.codesign = PathBuf::from("/usr/bin/false");
    let broken = Identity { signing: broken, ..identity.clone() };
    let e = sign_bundle(&bundle, &broken).unwrap_err().to_string();
    assert!(e.contains("Sandbar.app is not signed") && e.contains("codesign --sign exited 1") && e.contains("rm -rf"), "{e}");
}

#[cfg(target_os = "macos")]
fn copies_of_a_mach_o(dir: &Path, names: &[&str]) -> Vec<PathBuf> {
    std::fs::create_dir_all(dir).unwrap();
    names.iter().map(|name| {
        let path = dir.join(name);
        std::fs::copy("/usr/bin/true", &path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        path
    }).collect()
}

#[cfg(target_os = "macos")]
fn codesign_says(s: &Signing, args: &[&str], path: &Path) -> String {
    said(&s.command(&s.codesign).args(args).arg(path).output().unwrap())
}

#[cfg(target_os = "macos")]
#[test]
fn a_binary_carries_its_identifier_and_the_certificate_leaf_the_same_across_builds() {
    let identity = shared_identity();
    let mut requirements = Vec::new();
    for tag in ["signing-binary-a", "signing-binary-b"] {
        let path = copies_of_a_mach_o(&crate::test_dir(tag), &["sandbar"]).remove(0);
        assert!(!signed_as(&path, CLI_IDENTIFIER, identity), "a binary sandbar did not sign does not carry the requirement");
        assert_eq!(sign_binaries(&[(path.clone(), CLI_IDENTIFIER)], identity).unwrap(), [Signed::Signed]);
        let requirement = designated_requirement(&path, &identity.signing).unwrap();
        assert_eq!(requirement, requirement_for(CLI_IDENTIFIER, identity), "never a hash of the build");
        assert!(!requirement.contains("cdhash"), "{requirement}");
        assert!(signed_as(&path, CLI_IDENTIFIER, identity));
        assert!(!signed_as(&path, UI_IDENTIFIER, identity), "the requirement names the binary's role");
        let shown = codesign_says(&identity.signing, &["-dvv"], &path);
        assert!(shown.contains("Authority=sandbar-local") && shown.contains("Identifier=dev.sandbar.cli"), "{shown}");
        requirements.push(requirement);
    }
    assert_eq!(requirements[0], requirements[1], "two builds of one role under one certificate: one requirement");

    let other = another_identity("signing-binary-other");
    let path = copies_of_a_mach_o(&crate::test_dir("signing-binary-c"), &["sandbar"]).remove(0);
    sign_binaries(&[(path.clone(), CLI_IDENTIFIER)], identity).unwrap();
    assert!(!signed_as(&path, CLI_IDENTIFIER, &other), "an identity made afresh does not match the old signature");
    assert_eq!(sign_binaries(&[(path.clone(), CLI_IDENTIFIER)], &other).unwrap(), [Signed::Signed], "so the binary is signed again");
    let third = designated_requirement(&path, &other.signing).unwrap();
    assert_eq!(third, requirement_for(CLI_IDENTIFIER, &other));
    assert_ne!(requirements[0], third, "the requirement is anchored on the certificate leaf");
}

#[cfg(target_os = "macos")]
#[test]
fn a_linker_signed_ad_hoc_binary_is_signed_in_place_keeping_its_mode() {
    let identity = shared_identity();
    let dir = crate::test_dir("signing-binary-adhoc");
    let path = dir.join("sandbar");
    std::fs::create_dir_all(&dir).unwrap();
    let built = std::env::current_exe().unwrap();
    std::fs::copy(&built, &path).unwrap();
    match designated_requirement(&path, &identity.signing) {
        Ok(before) => assert!(before.contains("cdhash"), "what the linker leaves is ad-hoc: {before}"),
        Err(unsigned) => assert!(unsigned.to_string().contains("not signed at all"), "{unsigned:#}"),
    }
    assert_eq!(sign_binaries(&[(path.clone(), CLI_IDENTIFIER)], identity).unwrap(), [Signed::Signed]);
    assert_eq!(designated_requirement(&path, &identity.signing).unwrap(), requirement_for(CLI_IDENTIFIER, identity), "the ad-hoc signature is replaced");
    verify(&path, &identity.signing).unwrap();
    assert_eq!(mode(&path), mode(&built), "the signed copy keeps the mode");
    let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["sandbar"], "the copy it was signed through is not left behind");
}

#[cfg(target_os = "macos")]
#[test]
fn signing_again_leaves_a_binary_that_carries_its_requirement_untouched() {
    let identity = shared_identity();
    let path = copies_of_a_mach_o(&crate::test_dir("signing-binary-again"), &["sandbar"]).remove(0);
    sign_binaries(&[(path.clone(), CLI_IDENTIFIER)], identity).unwrap();
    let before = (std::fs::read(&path).unwrap(), std::fs::metadata(&path).unwrap().modified().unwrap());
    assert_eq!(sign_binaries(&[(path.clone(), CLI_IDENTIFIER)], identity).unwrap(), [Signed::Already]);
    assert_eq!((std::fs::read(&path).unwrap(), std::fs::metadata(&path).unwrap().modified().unwrap()), before, "nothing was rewritten");
}

#[cfg(target_os = "macos")]
#[test]
fn a_failing_codesign_leaves_every_binary_as_it_was_and_names_the_manual_steps() {
    let identity = shared_identity();
    let dir = crate::test_dir("signing-binary-fails");
    let paths = copies_of_a_mach_o(&dir, &["sandbar", "sandbar-ui"]);
    let before: Vec<Vec<u8>> = paths.iter().map(|path| std::fs::read(path).unwrap()).collect();
    let broken = Identity { signing: Signing { codesign: PathBuf::from("/usr/bin/false"), ..identity.signing.clone() }, ..identity.clone() };
    let e = sign_binaries(&[(paths[0].clone(), CLI_IDENTIFIER), (paths[1].clone(), UI_IDENTIFIER)], &broken).unwrap_err().to_string();
    assert!(e.contains("A binary of the release is not signed") && e.contains("codesign --sign exited 1") && e.contains("rm -rf"), "{e}");
    assert!(e.contains(&paths[0].display().to_string()), "the binary at fault is named: {e}");
    for (path, bytes) in paths.iter().zip(&before) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes, "{} is as it was", path.display());
    }
    let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["sandbar", "sandbar-ui"], "no signed copy is left behind");
}

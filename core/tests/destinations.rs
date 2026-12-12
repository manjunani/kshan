//! Destination config, secrets and the Test action (R-026, R-027, R-028).
//! No SMB server is available offline: SMB is covered by URL parsing and mount-table parsing;
//! a mounted share is handled by the same folder code tested here.

mod support;

use camhub_core::backup::smb::{find_mount, SmbUrl};
use camhub_core::backup::{BackupManager, DestinationKind, MemoryStore, SecretStore};
use std::sync::Arc;
use support::*;

#[test]
fn r026_three_kinds_listed() {
    let (tmp, m) = manager();
    let f = m.add_folder_destination("Disk".into(), tmp.path().to_string_lossy().into()).unwrap();
    let s = m.add_smb_destination("NAS".into(), "smb://nas.local/Backups/GoPro".into(), "me".into(), "pw".into()).unwrap();
    let o = m
        .add_s3_destination("Cloud".into(), "http://127.0.0.1:9".into(), "b".into(), "".into(), "/gopro/".into(), "AK".into(), "SK".into())
        .unwrap();
    let all = m.list_destinations().unwrap();
    assert_eq!(all.len(), 3);
    assert!(matches!(all[0].kind, DestinationKind::Folder { .. }));
    assert!(matches!(all[1].kind, DestinationKind::Smb { ref url, .. } if url == "smb://nas.local/Backups/GoPro"));
    match &all[2].kind {
        DestinationKind::S3 { region, prefix, .. } => assert_eq!((region.as_str(), prefix.as_str()), ("us-east-1", "gopro")),
        k => panic!("{k:?}"),
    }
    assert_eq!(f.keychain_account, None);
    assert_eq!(s.keychain_account, Some(format!("dest:{}", s.id)));
    assert!(m.add_folder_destination("Rel".into(), "relative/path".into()).is_err());
    assert!(m.add_smb_destination("Bad".into(), "http://x/y".into(), "".into(), "".into()).is_err());

    m.set_destination_enabled(o.id.clone(), false).unwrap();
    assert!(!m.list_destinations().unwrap()[2].enabled);
    m.remove_destination(o.id).unwrap();
    assert_eq!(m.list_destinations().unwrap().len(), 2);
}

#[test]
fn r027_test_action_folder() {
    let (tmp, m) = manager();
    let dir = tmp.path().join("drive");
    std::fs::create_dir_all(&dir).unwrap();
    let d = m.add_folder_destination("Disk".into(), dir.to_string_lossy().into()).unwrap();
    let r = m.test_destination(d.id);
    assert!(r.ok, "{}", r.message);
    assert!(r.message.contains("camhub-test-"));
    assert!(files_under(&dir).is_empty(), "test file is deleted");

    let gone = m.add_folder_destination("Gone".into(), tmp.path().join("missing").to_string_lossy().into()).unwrap();
    let r = m.test_destination(gone.id);
    assert!(!r.ok);
    assert!(r.message.contains("folder not found"), "{}", r.message);
}

#[test]
fn r027_test_action_s3() {
    let s3 = start_s3();
    let (_tmp, m) = manager();
    let d = m
        .add_s3_destination("S3".into(), s3.endpoint.clone(), S3_BUCKET.into(), "us-east-1".into(), "cam".into(), S3_KEY.into(), S3_SECRET.into())
        .unwrap();
    let r = m.test_destination(d.id);
    assert!(r.ok, "{}", r.message);
    assert!(files_under(s3.root.path()).iter().all(|f| !f.contains("camhub-test-")), "{:?}", files_under(s3.root.path()));

    let bad = m
        .add_s3_destination("Bad key".into(), s3.endpoint.clone(), S3_BUCKET.into(), "us-east-1".into(), "".into(), S3_KEY.into(), "wrong".into())
        .unwrap();
    let r = m.test_destination(bad.id);
    assert!(!r.ok);
    assert!(!r.message.is_empty());

    let offline = m
        .add_s3_destination("Offline".into(), "http://127.0.0.1:9".into(), S3_BUCKET.into(), "".into(), "".into(), S3_KEY.into(), S3_SECRET.into())
        .unwrap();
    assert!(!m.test_destination(offline.id).ok);
}

#[test]
fn r028_config_holds_no_secret() {
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemoryStore::default());
    let m = BackupManager::new(tmp.path().join("data"), secrets.clone());
    let pw = "nas-password-X7kq!";
    let sk = "s3-secret-key-P9wz";
    let s = m.add_smb_destination("NAS".into(), "smb://nas.local/Backups".into(), "me".into(), pw.into()).unwrap();
    let o = m
        .add_s3_destination("S3".into(), "http://127.0.0.1:9".into(), "b".into(), "".into(), "".into(), "AK".into(), sk.into())
        .unwrap();

    let data = tmp.path().join("data");
    for f in files_under(&data) {
        let bytes = std::fs::read(data.join(&f)).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(pw) && !text.contains(sk), "secret found in {f}");
    }
    let cfg = std::fs::read_to_string(data.join("destinations.json")).unwrap();
    assert!(cfg.contains(&format!("dest:{}", s.id)));
    assert_eq!(secrets.get(&format!("dest:{}", s.id)).unwrap().as_deref(), Some(pw));
    assert_eq!(secrets.get(&format!("dest:{}", o.id)).unwrap().as_deref(), Some(sk));

    m.remove_destination(s.id.clone()).unwrap();
    assert_eq!(secrets.get(&format!("dest:{}", s.id)).unwrap(), None);
}

#[test]
fn smb_url_parsing() {
    let u = SmbUrl::parse("smb://nas.local/Backups/GoPro/2026").unwrap();
    assert_eq!(u.host, "nas.local");
    assert_eq!(u.share, "Backups");
    assert_eq!(u.sub, vec!["GoPro", "2026"]);
    assert_eq!(u.share_url, "smb://nas.local/Backups");

    let u = SmbUrl::parse("smb://192.168.1.20:445/My%20Share/a%20b").unwrap();
    assert_eq!((u.port, u.share.as_str()), (Some(445), "My Share"));
    assert_eq!(u.sub, vec!["a b"]);
    assert_eq!(u.share_url, "smb://192.168.1.20:445/My%20Share");

    assert!(SmbUrl::parse("smb://nas.local/").is_err());
    assert!(SmbUrl::parse("afp://nas.local/x").is_err());
    assert!(SmbUrl::parse("not a url").is_err());
}

#[test]
fn smb_existing_mount_is_found() {
    let out = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
               //me@NAS.local/My%20Share on /Volumes/My Share (smbfs, nodev, nosuid, mounted by me)\n\
               //GUEST:@other/Backups on /Volumes/Backups-1 (smbfs, nodev, nosuid, mounted by me)\n";
    assert_eq!(find_mount(out, "nas.local", "My Share"), Some("/Volumes/My Share".into()));
    assert_eq!(find_mount(out, "other", "backups"), Some("/Volumes/Backups-1".into()));
    assert_eq!(find_mount(out, "nas.local", "Backups"), None);
}

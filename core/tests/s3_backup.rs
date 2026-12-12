//! S3 backup with multipart upload that resumes after an interruption (R-032).
//! Disk on the build machine is short, so the clip is 40 MiB with an 10 MiB threshold and 8 MiB
//! parts (5 parts) instead of 300 MB / 100 MB / 16 MiB; the code path is the same.

mod support;

use camhub_core::common::NoProgress;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use support::*;

const MIB: u64 = 1024 * 1024;

#[test]
fn r032_multipart_resumes_and_skips_completed_parts() {
    let s3 = start_s3();
    let (tmp, mut m) = manager();
    m.set_multipart(10 * MIB, 8 * MIB);
    let src = FakeSource::new(&tmp.path().join("camera"));
    let big = "100GOPRO/GX011483.MP4";
    let small = "100GOPRO/GOPR1484.JPG";
    let big_data = bytes(42, (40 * MIB) as usize);
    src.add(big, &big_data);
    src.add(small, &bytes(3, 700_000));
    drop(big_data);
    let d = m
        .add_s3_destination("S3".into(), s3.endpoint.clone(), S3_BUCKET.into(), "us-east-1".into(), "gopro".into(), S3_KEY.into(), S3_SECRET.into())
        .unwrap();

    // Run 1: stop after two 8 MiB parts of the big clip.
    let r = m.run_backup(&src, CancelAfter::new("Copying GX011483", 16 * MIB)).unwrap();
    assert!(r.cancelled, "{r:?}");
    assert!(!m.has_verified_copy(big.into()).unwrap());
    let first = s3.part_uploads.load(Ordering::SeqCst);
    assert!(first >= 1 && first < 5, "parts sent before the abort: {first}");
    assert!(!s3.root.path().join(S3_BUCKET).join("gopro").join(big).exists());

    // Run 2: resumes, sends only the missing parts.
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert!(!r.cancelled);
    assert_eq!(r.failed, 0, "{:?}", r.errors);
    let second = s3.part_uploads.load(Ordering::SeqCst) - first;
    assert_eq!(first + second, 5, "resumed upload skipped the {first} completed parts");
    assert!(m.has_verified_copy(big.into()).unwrap());
    assert!(m.has_verified_copy(small.into()).unwrap());
    assert_eq!(m.clip_copies(vec![big.into()]).unwrap()[0].verified_destination_ids, vec![d.id.clone()]);

    let stored = s3.root.path().join(S3_BUCKET).join("gopro").join(big);
    assert_eq!(std::fs::metadata(&stored).unwrap().len(), 40 * MIB);
    assert_eq!(sha_hex(&std::fs::read(&stored).unwrap()), sha_hex(&std::fs::read(src.root.join(big)).unwrap()));

    // Run 3: nothing left to do.
    let r = m.run_backup(&src, Arc::new(NoProgress)).unwrap();
    assert_eq!((r.copied, r.skipped), (0, 2));
    assert_eq!(s3.part_uploads.load(Ordering::SeqCst), 5);
}

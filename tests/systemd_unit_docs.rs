//! RUNNER.md's manual-setup section reproduces the systemd unit both
//! installers ship; keep the copy identical so the documented setup gets
//! the same ordering and environment as an installed one.

#[test]
fn runner_md_shows_the_shipped_systemd_unit() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let unit = std::fs::read_to_string(root.join("deploy/slickchook.service")).unwrap();
    let runner = std::fs::read_to_string(root.join("RUNNER.md")).unwrap();
    let heading = "Create `/etc/systemd/system/slickchook.service`";
    let section = &runner[runner.find(heading).expect("RUNNER.md unit section")..];
    let block = section
        .split("```ini\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("ini block after the unit heading");
    assert_eq!(
        block, unit,
        "update RUNNER.md to match deploy/slickchook.service"
    );
}

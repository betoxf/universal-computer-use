use zbus::connection::Builder;
use zbus::zvariant::OwnedObjectPath;

use super::focused;
use crate::tree::AtspiElement;
use crate::tree::vocabulary::states::{EDITABLE, FOCUSED};

const OWNER: &str = "org.agentdesktop.FocusFixture";

#[test]
fn expired_focus_reads_and_grabs_preserve_the_deadline_error() {
    use agent_desktop_core::{Deadline, ErrorCode};
    let bus = crate::system::SharedBus::default();
    let element = AtspiElement::new(OWNER, "/entry", 1);
    let deadline = Deadline::detached_after(0).unwrap();
    for error in [
        super::read(&bus, &element, deadline).unwrap_err(),
        super::grab(&bus, &element, deadline).unwrap_err(),
    ] {
        assert_eq!(error.code, ErrorCode::Timeout);
        assert!(error.details.is_some(), "deadline metadata survives");
    }
}

struct Accessible {
    states: Option<u32>,
    interfaces: Vec<&'static str>,
    parent: &'static str,
}

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Accessible {
    fn get_state(&self) -> Result<Vec<u32>, zbus::fdo::Error> {
        self.states
            .map(|states| vec![states, 0])
            .ok_or_else(|| zbus::fdo::Error::TimedOut("fixture state timeout".into()))
    }

    fn get_interfaces(&self) -> Vec<&str> {
        self.interfaces.clone()
    }

    #[zbus(property)]
    fn parent(&self) -> (String, OwnedObjectPath) {
        (
            OWNER.to_owned(),
            self.parent.try_into().expect("parent path"),
        )
    }
}

struct Component {
    hit: &'static str,
    owner: &'static str,
    reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[zbus::interface(name = "org.a11y.atspi.Component")]
impl Component {
    fn get_extents(&self, _coordinates: u32) -> (i32, i32, i32, i32) {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (9, 0, 355, 34)
    }

    fn get_accessible_at_point(
        &self,
        _x: i32,
        _y: i32,
        _coordinates: u32,
    ) -> (String, OwnedObjectPath) {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (
            self.owner.to_owned(),
            self.hit.try_into().expect("hit path"),
        )
    }
}

#[test]
fn focused_internal_editor_is_proven_only_under_its_entry() {
    for component in [true, false] {
        for (entry_focused, editor_focused, editable, parent, hit_owner, hit, expected) in [
            (false, true, true, "/entry", OWNER, "/placeholder", true),
            (false, true, true, "/entry", OWNER, "/editor", true),
            (false, false, true, "/entry", OWNER, "/placeholder", false),
            (false, true, true, "/other", OWNER, "/placeholder", false),
            (false, true, false, "/entry", OWNER, "/editor", false),
            (
                false,
                true,
                true,
                "/entry",
                "org.agentdesktop.Other",
                "/editor",
                false,
            ),
            (false, true, true, "/entry", OWNER, "/missing", false),
            (true, false, false, "/entry", OWNER, "/missing", true),
        ] {
            let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (near, far) = std::os::unix::net::UnixStream::pair().expect("socket pair");
            let (client, server) = zbus::block_on(async {
                futures_lite::future::zip(
                    Builder::async_io_unix_stream(near).p2p().build(),
                    Builder::async_io_unix_stream(far)
                        .server(zbus::Guid::generate())
                        .expect("guid")
                        .p2p()
                        .serve_at(
                            "/entry",
                            Accessible {
                                states: Some(
                                    (1 << EDITABLE) | if entry_focused { 1 << FOCUSED } else { 0 },
                                ),
                                interfaces: if component {
                                    vec!["org.a11y.atspi.Component"]
                                } else {
                                    vec![]
                                },
                                parent: "/frame",
                            },
                        )
                        .expect("entry")
                        .serve_at(
                            "/entry",
                            Component {
                                hit,
                                owner: hit_owner,
                                reads: reads.clone(),
                            },
                        )
                        .expect("component")
                        .serve_at(
                            "/placeholder",
                            Accessible {
                                states: Some(0),
                                interfaces: vec!["org.a11y.atspi.Text"],
                                parent: "/editor",
                            },
                        )
                        .expect("placeholder")
                        .serve_at(
                            "/editor",
                            Accessible {
                                states: Some(if editor_focused { 1 << FOCUSED } else { 0 }),
                                interfaces: if editable {
                                    vec!["org.a11y.atspi.Text", "org.a11y.atspi.EditableText"]
                                } else {
                                    vec!["org.a11y.atspi.Text"]
                                },
                                parent,
                            },
                        )
                        .expect("editor")
                        .build(),
                )
                .await
            });
            let _server = server.expect("server");
            let client = client.expect("client");
            let entry = AtspiElement::new(OWNER, "/entry", 1);
            let actual = zbus::block_on(focused(&client, &entry))
                .expect("a readable entry retains the ordinary focus-acquisition path");
            assert_eq!(
                actual,
                expected && (entry_focused || component),
                "entry_focused={entry_focused}, editor_focused={editor_focused}, editable={editable}, parent={parent}, owner={hit_owner}"
            );
            if !component {
                assert_eq!(
                    reads.load(std::sync::atomic::Ordering::SeqCst),
                    0,
                    "unadvertised Component must receive no reads"
                );
            }
        }
    }
}

#[test]
fn focus_state_bus_timeouts_keep_the_platform_cause() {
    let (near, far) = std::os::unix::net::UnixStream::pair().unwrap();
    let (client, server) = zbus::block_on(async {
        futures_lite::future::zip(
            Builder::async_io_unix_stream(near).p2p().build(),
            Builder::async_io_unix_stream(far)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(
                    "/entry",
                    Accessible {
                        states: None,
                        interfaces: vec![],
                        parent: "/frame",
                    },
                )
                .unwrap()
                .build(),
        )
        .await
    });
    let _server = server.unwrap();
    let client = client.unwrap();
    let error =
        zbus::block_on(focused(&client, &AtspiElement::new(OWNER, "/entry", 1))).unwrap_err();
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Timeout);
    assert!(
        error
            .platform_detail
            .unwrap()
            .contains("fixture state timeout")
    );
}

mod grab_seam {
    use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode};

    use super::super::{grab, read};
    use crate::tree::AtspiElement;
    use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
    use crate::tree::test_support::scripted_tree::{Grab, ScriptedApp, ScriptedNode};
    use crate::tree::vocabulary::states::{SHOWING, VISIBLE};

    const PREFIX: &str = "input::physical::keyboard_focus::tests::grab_seam::";

    fn app(grab: Grab) -> ScriptedApp {
        let mut entry = ScriptedNode::frame("Entry", &[SHOWING, VISIBLE]);
        entry.grab = grab;
        let mut frame = ScriptedNode::frame("Window", &[SHOWING, VISIBLE]);
        frame.children = vec![entry];
        ScriptedApp {
            name: "grab-app".to_owned(),
            frames: vec![frame],
        }
    }

    fn nothing(_: &AtspiSeam) -> ((), Vec<(String, String)>) {
        ((), Vec::new())
    }

    fn entry(scene: &Scene) -> AtspiElement {
        let frame = scene.frame(0, 0);
        let mut entry = AtspiElement::new(frame.bus_name(), "/scripted/2", scene.pid);
        entry.set_ancestry(crate::tree::element::ancestry::of_root(&frame));
        entry
    }

    fn run(name: &str, grab_script: Grab, check: impl FnOnce(&Scene, &AtspiElement)) {
        drive(
            &format!("{PREFIX}{name}"),
            &[app(grab_script)],
            nothing,
            |scene| {
                check(scene, &entry(scene));
            },
        );
    }

    fn short() -> Deadline {
        Deadline::after(1_500).expect("a deadline")
    }

    fn roomy() -> Deadline {
        Deadline::after(60_000).expect("a deadline")
    }

    #[test]
    fn a_grab_the_toolkit_answers_takes_the_focus_the_read_sees() {
        run(
            "a_grab_the_toolkit_answers_takes_the_focus_the_read_sees",
            Grab::Granted,
            |scene, entry| {
                assert!(!read(&scene.bus, entry, short()).expect("a read"));
                grab(&scene.bus, entry, short()).expect("answered");
                assert!(read(&scene.bus, entry, short()).expect("a read"));
            },
        );
    }

    #[test]
    fn a_grab_whose_reply_never_comes_is_uncertain_not_delivered_and_names_the_focus_outcome() {
        run(
            "a_grab_whose_reply_never_comes_is_uncertain_not_delivered_and_names_the_focus_outcome",
            Grab::Hangs,
            |scene, entry| {
                let error = grab(&scene.bus, entry, short()).expect_err("no reply");
                assert_eq!(error.code, ErrorCode::Timeout);
                assert_eq!(error.disposition, DeliverySemantics::uncertain());
                let details = error.details.as_ref().expect("details");
                assert_eq!(details["focus_outcome"], "uncertain");
                assert_eq!(details["physical_delivery_started"], false);
            },
        );
    }

    #[test]
    fn a_grab_the_toolkit_refuses_with_an_error_reply_is_a_clean_refusal() {
        run(
            "a_grab_the_toolkit_refuses_with_an_error_reply_is_a_clean_refusal",
            Grab::Refuses,
            |scene, entry| {
                let error = grab(&scene.bus, entry, roomy()).expect_err("refused");
                assert_eq!(error.disposition, DeliverySemantics::not_delivered());
                assert_eq!(
                    error.details.as_ref().expect("details")["check"],
                    "target_focus"
                );
            },
        );
    }

    #[test]
    fn a_grab_answered_but_never_shown_is_delivered_unverified_with_the_focus_outcome_uncertain() {
        run(
            "a_grab_answered_but_never_shown_is_delivered_unverified_with_the_focus_outcome_uncertain",
            Grab::Ignored,
            |scene, entry| {
                let lease = agent_desktop_core::InteractionLease::guarded(
                    Deadline::after(10_000).expect("a deadline"),
                    (),
                )
                .expect("a lease");
                let world =
                    crate::input::physical::target_world::LiveWorld::new(&scene.bus, &lease);
                let error = super::super::prepare(
                    &world,
                    entry,
                    agent_desktop_core::InteractionPolicy::headed(),
                    Deadline::after(10_000).unwrap(),
                )
                .expect_err("the focus never showed");
                assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
                let details = error.details.as_ref().expect("details");
                assert_eq!(details["focus_outcome"], "uncertain");
                assert_eq!(details["physical_delivery_started"], false);
                assert_eq!(details["check"], "target_focus");
            },
        );
    }

    #[test]
    fn a_grab_the_toolkit_honours_lets_the_keys_go() {
        run(
            "a_grab_the_toolkit_honours_lets_the_keys_go",
            Grab::Granted,
            |scene, entry| {
                let lease = agent_desktop_core::InteractionLease::guarded(
                    Deadline::after(10_000).expect("a deadline"),
                    (),
                )
                .expect("a lease");
                let world =
                    crate::input::physical::target_world::LiveWorld::new(&scene.bus, &lease);
                super::super::prepare(
                    &world,
                    entry,
                    agent_desktop_core::InteractionPolicy::headed(),
                    Deadline::after(10_000).unwrap(),
                )
                .expect("focused after the grab");
            },
        );
    }

    #[test]
    fn a_session_with_no_runtime_directory_refuses_before_the_grab() {
        drive(
            &format!("{PREFIX}a_session_with_no_runtime_directory_refuses_before_the_grab"),
            &[app(Grab::Granted)],
            |_| ((), vec![("XDG_RUNTIME_DIR".to_owned(), String::new())]),
            |scene| {
                let entry = entry(scene);
                let lease = agent_desktop_core::InteractionLease::guarded(short(), ()).unwrap();
                let world =
                    crate::input::physical::target_world::LiveWorld::new(&scene.bus, &lease);
                let error = crate::input::physical::target_keyboard::target_steps(
                    &world,
                    &entry,
                    &agent_desktop_core::Action::TypeText("x".to_owned()),
                    agent_desktop_core::InteractionPolicy::headed(),
                    short(),
                )
                .expect_err("nothing can record held input");
                let details = error.details.as_ref().expect("details");
                assert_eq!(details["cause"], "held_input_unrecorded");
                assert_eq!(error.disposition, DeliverySemantics::not_delivered());
                assert!(!read(&scene.bus, &entry, short()).expect("the grab never went"));
            },
        );
    }
}

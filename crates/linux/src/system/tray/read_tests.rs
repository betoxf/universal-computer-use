use crate::tree::test_support::helpers::p2p_pair;
use std::collections::HashMap;

use agent_desktop_core::Deadline;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::TrayTarget;

struct Item(&'static str);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn title(&self) -> &str {
        "通知"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        self.0
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        "/Menu".try_into().unwrap()
    }

    fn activate(&self, _x: i32, _y: i32) {}
}

struct Menu(bool);

type LayoutReply = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(
        &self,
        _parent: i32,
        _depth: i32,
        _properties: Vec<String>,
    ) -> zbus::fdo::Result<LayoutReply> {
        if self.0 {
            Err(zbus::fdo::Error::Failed("layout read refused".into()))
        } else {
            Ok((1, (0, HashMap::new(), Vec::new())))
        }
    }
}

#[test]
fn unreadable_tray_menu_is_not_a_complete_empty_menu() {
    for refuse in [false, true] {
        let (client, _server) = connection("Active", refuse);
        let target = TrayTarget {
            owner: ":1.20".into(),
            object_path: "/Item".into(),
            menu_path: None,
            entry_id: None,
            label_path: Vec::new(),
        };
        let result = super::describe(&client, target, Deadline::after(2_000).unwrap());
        if refuse {
            let error = result.err().expect("failed layout cannot become no menu");
            assert!(
                error
                    .platform_detail
                    .unwrap()
                    .contains("layout read refused")
            );
        } else {
            let item = result.expect("an independently served empty menu is readable");
            assert_eq!(item.evidence.title, "通知");
            assert!(
                item.evidence
                    .methods
                    .iter()
                    .any(|method| method == "Activate")
            );
            assert!(item.layout.unwrap().root.children.is_empty());
        }
    }
}

fn connection(status: &'static str, refuse: bool) -> (zbus::Connection, zbus::Connection) {
    p2p_pair(|builder| {
        builder
            .serve_at("/Item", Item(status))
            .unwrap()
            .serve_at("/Menu", Menu(refuse))
            .unwrap()
    })
}

#[test]
fn unknown_tray_status_cannot_authorize_semantic_delivery() {
    for status in ["Active", "Passive", "NeedsAttention", "", "unreadable"] {
        let (client, _server) = connection(status, false);
        let target = TrayTarget {
            owner: ":1.20".into(),
            object_path: "/Item".into(),
            menu_path: None,
            entry_id: None,
            label_path: Vec::new(),
        };
        let read = super::super::item::read(&client, &target, Deadline::after(2_000).unwrap());
        if matches!(status, "Active" | "Passive" | "NeedsAttention") {
            assert_eq!(read.unwrap().passive, status == "Passive");
        } else {
            let error = read.expect_err("unknown Status must not become visible");
            assert_eq!(error.code, agent_desktop_core::ErrorCode::AppUnresponsive);
            assert_eq!(
                error.disposition,
                agent_desktop_core::DeliverySemantics::not_delivered()
            );
        }
    }
}

const INTROSPECTION: &str = r#"<node><interface name="org.kde.StatusNotifierItem"><method name="Activate"/></interface></node>"#;

#[derive(Clone)]
enum MenuReply {
    Served,
    Absent(zbus::fdo::Error),
}

fn getall_rejecting_peer(menu: MenuReply) -> (zbus::Connection, zbus::Connection) {
    use futures_lite::StreamExt;
    use zbus::zvariant::{ObjectPath, Value};
    let (client, server) = p2p_pair(|builder| builder);
    let peer = server.clone();
    let mut calls = zbus::MessageStream::from(&peer);
    server
        .executor()
        .spawn(
            async move {
                while let Some(Ok(call)) = calls.next().await {
                    let header = call.header();
                    let member = header.member().map(|name| name.to_string());
                    let body = call.body();
                    let reply = match member.as_deref() {
                        Some("Introspect") => peer.reply(&header, &INTROSPECTION).await,
                        Some("Get") => {
                            let (_, name): (String, String) = body.deserialize().unwrap();
                            match (name.as_str(), menu.clone()) {
                                ("Title", _) => peer.reply(&header, &Value::from("通知")).await,
                                ("Status", _) => peer.reply(&header, &Value::from("Active")).await,
                                ("Menu", MenuReply::Served) => {
                                    let path = ObjectPath::from_static_str_unchecked("/Menu");
                                    peer.reply(&header, &Value::ObjectPath(path)).await
                                }
                                ("Menu", MenuReply::Absent(error)) => {
                                    peer.reply_dbus_error(&header, error).await
                                }
                                _ => {
                                    peer.reply_dbus_error(
                                        &header,
                                        zbus::fdo::Error::UnknownProperty(name.clone()),
                                    )
                                    .await
                                }
                            }
                        }
                        _ => {
                            peer.reply_dbus_error(
                                &header,
                                zbus::fdo::Error::NotSupported("unserved".into()),
                            )
                            .await
                        }
                    };
                    reply.unwrap();
                }
            },
            "getall-rejecting-peer",
        )
        .detach();
    (client, server)
}

fn item_target() -> TrayTarget {
    TrayTarget {
        owner: ":1.20".into(),
        object_path: "/Item".into(),
        menu_path: None,
        entry_id: None,
        label_path: Vec::new(),
    }
}

#[test]
fn an_item_that_rejects_getall_still_yields_identifier_and_menu() {
    let (client, _server) = getall_rejecting_peer(MenuReply::Served);
    let read = super::super::item::read(&client, &item_target(), Deadline::after(2_000).unwrap())
        .expect("per-property reads need no GetAll");
    assert_eq!(read.title, "通知");
    assert_eq!(read.menu.as_deref(), Some("/Menu"));
    assert!(read.methods.iter().any(|method| method == "Activate"));
}

#[test]
fn an_absent_optional_property_is_absent_and_not_a_fault() {
    for error in [
        zbus::fdo::Error::UnknownProperty("Menu".into()),
        zbus::fdo::Error::InvalidArgs("Menu".into()),
    ] {
        let (client, _server) = getall_rejecting_peer(MenuReply::Absent(error.clone()));
        let read =
            super::super::item::read(&client, &item_target(), Deadline::after(2_000).unwrap())
                .expect("a missing Menu is not a fault");
        assert_eq!(read.menu, None, "{error:?}");
        assert_eq!(read.title, "通知", "{error:?}");
    }
}

#[test]
fn a_property_read_that_fails_for_another_reason_stays_a_fault() {
    let (client, _server) = getall_rejecting_peer(MenuReply::Absent(zbus::fdo::Error::Failed(
        "refused".into(),
    )));
    let error = super::super::item::read(&client, &item_target(), Deadline::after(2_000).unwrap())
        .expect_err("a refused Menu read is a fault");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::ActionFailed);
}

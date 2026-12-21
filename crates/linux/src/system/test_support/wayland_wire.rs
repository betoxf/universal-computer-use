use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::thread::{self, JoinHandle};

pub(crate) const DISPLAY: u32 = 1;
pub(crate) const REGISTRY: u32 = 2;
const SYNC_OPCODE: u32 = 0;
const REGISTRY_BIND: u32 = 0;

pub(crate) struct Request {
    pub(crate) object: u32,
    pub(crate) opcode: u32,
    pub(crate) body: Vec<u8>,
}

pub(crate) struct Binding {
    pub(crate) name: u32,
    pub(crate) id: u32,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn read_request(stream: &mut UnixStream) -> Request {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header).expect("a request header");
    let size_and_opcode = word(&header, 4);
    let size = (size_and_opcode >> 16) as usize;
    let mut body = vec![0u8; size - 8];
    stream.read_exact(&mut body).expect("a request body");
    Request {
        object: word(&header, 0),
        opcode: size_and_opcode & 0xffff,
        body,
    }
}

pub(crate) fn read_until_sync(stream: &mut UnixStream) -> Vec<Request> {
    let mut requests = Vec::new();
    loop {
        let request = read_request(stream);
        let done = request.object == DISPLAY && request.opcode == SYNC_OPCODE;
        requests.push(request);
        if done {
            return requests;
        }
    }
}

pub(crate) fn sync_callback(requests: &[Request]) -> u32 {
    word(&requests.last().expect("a sync request").body, 0)
}

pub(crate) fn string_arg(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let length = u32::try_from(text.len() + 1).expect("a short string");
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    bytes
}

pub(crate) fn words(values: &[i64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| (*value as i32).to_le_bytes())
        .collect()
}

pub(crate) fn event(object: u32, opcode: u32, args: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + args.len()).expect("a short event");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&object.to_le_bytes());
    bytes.extend_from_slice(&((size << 16) | opcode).to_le_bytes());
    bytes.extend_from_slice(args);
    bytes
}

pub(crate) fn global(name: u32, interface: &str, version: u32) -> Vec<u8> {
    let mut args = name.to_le_bytes().to_vec();
    args.extend(string_arg(interface));
    args.extend(version.to_le_bytes());
    event(REGISTRY, 0, &args)
}

pub(crate) fn global_remove(name: u32) -> Vec<u8> {
    event(REGISTRY, 1, &name.to_le_bytes())
}

pub(crate) fn callback_done(callback: u32) -> Vec<u8> {
    event(callback, 0, &words(&[0]))
}

pub(crate) fn bindings(requests: &[Request]) -> Vec<Binding> {
    requests
        .iter()
        .filter(|request| request.object == REGISTRY && request.opcode == REGISTRY_BIND)
        .map(|request| {
            let interface_length = word(&request.body, 4) as usize;
            let padded = interface_length.div_ceil(4) * 4;
            Binding {
                name: word(&request.body, 0),
                id: word(&request.body, 8 + padded + 4),
            }
        })
        .collect()
}

pub(crate) fn request_target(requests: &[Request], object: u32, opcode: u32) -> u32 {
    let request = requests
        .iter()
        .find(|request| request.object == object && request.opcode == opcode)
        .expect("the expected request");
    word(&request.body, 0)
}

pub(crate) fn spawn_compositor(
    mut stream: UnixStream,
    script: impl FnOnce(&mut UnixStream) + Send + 'static,
) -> JoinHandle<UnixStream> {
    thread::spawn(move || {
        script(&mut stream);
        stream
    })
}

const TOPLEVEL_MANAGER: u32 = 7;
const FIRST_SERVER_ID: u32 = 0xff00_0000;

/// Serves the toplevel list of one compositor connection: one handle per title,
/// carrying the activated state where `activated` says so. A reader takes one
/// connection and reads it once.
pub(crate) fn serve_toplevels(stream: &mut UnixStream, handles: &[(String, bool)]) {
    first_round(
        stream,
        &[(TOPLEVEL_MANAGER, "zwlr_foreign_toplevel_manager_v1", 3)],
    );
    let requests = read_until_sync(stream);
    let Some(manager) = bindings(&requests).first().map(|binding| binding.id) else {
        return;
    };
    let mut reply = Vec::new();
    for (index, (title, activated)) in handles.iter().enumerate() {
        let id = FIRST_SERVER_ID + u32::try_from(index).expect("few handles");
        reply.extend(event(manager, 0, &id.to_le_bytes()));
        reply.extend(event(id, 0, &string_arg(title)));
        reply.extend(event(id, 1, &string_arg("org.example")));
        let state: Vec<u8> = if *activated {
            2u32.to_ne_bytes().to_vec()
        } else {
            Vec::new()
        };
        let mut array = u32::try_from(state.len())
            .expect("a short array")
            .to_le_bytes()
            .to_vec();
        array.extend(state);
        reply.extend(event(id, 4, &array));
        reply.extend(event(id, 5, &[]));
    }
    reply.extend(callback_done(sync_callback(&requests)));
    send(stream, &reply);
}

pub(crate) fn send(stream: &mut UnixStream, bytes: &[u8]) {
    stream.write_all(bytes).expect("the client is listening");
}

pub(crate) fn first_round(stream: &mut UnixStream, globals: &[(u32, &str, u32)]) {
    let requests = read_until_sync(stream);
    let mut reply = Vec::new();
    for (name, interface, version) in globals {
        reply.extend(global(*name, interface, *version));
    }
    reply.extend(callback_done(sync_callback(&requests)));
    send(stream, &reply);
}

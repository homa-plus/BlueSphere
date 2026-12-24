//! A large edit in view of a client that reads slower than the changes come: the client stays
//! connected and ends with the blocks, the light (#2208) and the block entities (#2244) the
//! server has.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

mod memory_stream;

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use memory_stream::Mem;
use soulshale_base::ChunkPos;
use soulshale_chunk::Section;
use soulshale_data::block::{BlockState, ids as block};
use soulshale_game::level::BlockEntity;
use soulshale_nbt::Budget;
use soulshale_protocol::client::{ClientError, TestClient};
use soulshale_protocol::codec::{Decode, Reader};
use soulshale_protocol::ids::play::clientbound as ids;
use soulshale_protocol::packets::common::ClientInfo;
use soulshale_protocol::packets::handshake::Intent;
use soulshale_protocol::packets::play::clientbound::BlockEntityData;
use soulshale_protocol::packets::play::serverbound::{
    AcceptTeleportation, ChunkBatchReceived, ClientInformation, KeepAlive, PlayerLoaded,
};
use soulshale_protocol::sets::ClientboundPlay;
use soulshale_protocol::text::Component;
use soulshale_protocol::types::{GameProfile, Uuid};
use soulshale_server::{ServerBuilder, ServerHandle, VirtualOpener, WorldId};

/// Creative: the edits bury the player, which would suffocate on a slow machine and then get no
/// more chunks.
const PROPERTIES: &str = "view-distance=4\nsimulation-distance=4\nspawn-protection=0\n\
    gamemode=creative\n\
    level-seed=1194\nlevel-type=minecraft:flat\ngenerate-structures=false\n\
    generator-settings={\"layers\":[{\"block\":\"minecraft:bedrock\",\"height\":1}],\
    \"biome\":\"minecraft:the_void\"}\n";

/// The view distance of the server and the clients.
const VIEW: i32 = 4;
/// The edited chunks: -EDGE..=EDGE in x and z.
const EDGE: i32 = 1;
/// Sections of a chunk.
const SECTIONS: usize = 24;

/// A light layer's levels; `None` while the server never sent it.
type Layer = Option<Vec<u8>>;

/// What the client knows of a chunk.
struct Seen {
    blocks: Vec<Vec<u16>>,
    light: [Vec<Layer>; 2],
    /// The data of the block entities by position.
    data: HashMap<(i32, i32, i32), Vec<u8>>,
    /// The number of the packet the chunk came with.
    at: usize,
}

struct Client {
    name: String,
    conn: TestClient<Mem>,
    chunks: HashMap<(i32, i32), Seen>,
    /// The number of the last block change of a chunk.
    changed: HashMap<(i32, i32), usize>,
    packets: usize,
    bytes: usize,
    /// Chunk packets of chunks the client had already.
    again: usize,
}

impl Client {
    fn join(server: &Running, name: &str) -> Client {
        let profile = GameProfile {
            id: Uuid::offline(name),
            name: name.to_owned(),
            properties: Vec::new(),
        };
        let conn = server
            .opener
            .open_remote(profile, ([127, 0, 0, 1], 0).into());
        let mut conn = TestClient::new(Mem::new(conn));
        conn.handshake("localhost", 25565, Intent::Login).unwrap();
        conn.login(name, None).unwrap();
        conn.configure().unwrap();
        conn.send(&ClientInformation(ClientInfo {
            view_distance: i8::try_from(VIEW).unwrap(),
            ..ClientInfo::default()
        }))
        .unwrap();
        conn.stream_mut().wait = Duration::from_millis(5);
        let mut client = Client {
            name: name.to_owned(),
            conn,
            chunks: HashMap::new(),
            changed: HashMap::new(),
            packets: 0,
            bytes: 0,
            again: 0,
        };
        client.read_until_settled(server);
        client
    }

    /// Reads until the server has sent everything it still had for the client: on a busy machine
    /// the light of a large edit can take longer than any silence worth waiting for.
    fn read_until_settled(&mut self, server: &Running) {
        let limit = Instant::now() + Duration::from_secs(90);
        loop {
            let owes = server.owes(&self.name);
            self.read_until_quiet(limit);
            if !owes {
                return;
            }
        }
    }

    /// Reads until no block, chunk or light packet came for a second.
    fn read_until_quiet(&mut self, limit: Instant) {
        let mut last = Instant::now();
        while last.elapsed() < Duration::from_secs(1) {
            assert!(Instant::now() < limit, "the packets do not end");
            match self.conn.recv_raw() {
                Ok(raw) => {
                    if self.handle(&raw) {
                        last = Instant::now();
                    }
                }
                Err(ClientError::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => panic!("disconnected: {e:?}"),
            }
        }
    }

    /// Whether the packet was about blocks, chunks or light.
    fn handle(&mut self, raw: &[u8]) -> bool {
        self.packets += 1;
        self.bytes += raw.len();
        let mut r = Reader::new(raw);
        let id = r.varint().unwrap();
        if id == ids::BLOCK_ENTITY_DATA {
            let d = BlockEntityData::decode(&mut r).unwrap();
            let chunk = self.chunks.get_mut(&(d.pos.x >> 4, d.pos.z >> 4)).unwrap();
            chunk.data.insert((d.pos.x, d.pos.y, d.pos.z), d.nbt);
            return true;
        }
        if id == ids::LIGHT_UPDATE {
            let at = (r.varint().unwrap(), r.varint().unwrap());
            if let Some(seen) = self.chunks.get_mut(&at) {
                read_light(&mut r, &mut seen.light);
            }
            return true;
        }
        let Ok(packet) = ClientboundPlay::decode(raw) else {
            return false;
        };
        match packet {
            ClientboundPlay::Disconnect(d) => panic!("disconnected: {d:?}"),
            ClientboundPlay::KeepAlive(k) => self.conn.send(&KeepAlive { id: k.id }).unwrap(),
            ClientboundPlay::ChunkBatchFinished(_) => self
                .conn
                .send(&ChunkBatchReceived {
                    desired_chunks_per_tick: 9.0,
                })
                .unwrap(),
            ClientboundPlay::PlayerPosition(t) => {
                let pos = t.change.position;
                self.conn
                    .send(&AcceptTeleportation {
                        id: t.teleport_id,
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                        y_rot: t.change.y_rot,
                        x_rot: t.change.x_rot,
                    })
                    .unwrap();
            }
            ClientboundPlay::LevelChunkWithLight(c) => {
                if self.chunks.is_empty() {
                    self.conn.send(&PlayerLoaded).unwrap();
                }
                let mut seen = Seen {
                    blocks: Vec::new(),
                    light: [vec![None; SECTIONS + 2], vec![None; SECTIONS + 2]],
                    data: HashMap::new(),
                    at: self.packets,
                };
                let mut r = Reader::new(&c.data.0);
                for _ in 0..r.varint().unwrap() {
                    r.varint().unwrap();
                    for _ in 0..r.varint().unwrap() {
                        r.take(8).unwrap();
                    }
                }
                let size = usize::try_from(r.varint().unwrap()).unwrap();
                let mut sections = r.take(size).unwrap();
                while !sections.is_empty() {
                    let section = Section::read(&mut sections).unwrap();
                    let states = (0..4096).map(|i| section.block(i & 15, i >> 8, i >> 4 & 15));
                    seen.blocks.push(states.collect());
                }
                for _ in 0..r.varint().unwrap() {
                    let xz = i32::from(r.take(1).unwrap()[0]);
                    let y = i16::from_be_bytes(r.take(2).unwrap().try_into().unwrap());
                    r.varint().unwrap();
                    let size =
                        soulshale_nbt::read::skip_network(r.rest(), &mut Budget::new(1 << 20, 512))
                            .unwrap();
                    let nbt = r.take(size).unwrap().to_vec();
                    let at = (c.x * 16 + (xz >> 4), i32::from(y), c.z * 16 + (xz & 15));
                    seen.data.insert(at, nbt);
                }
                read_light(&mut r, &mut seen.light);
                if self.chunks.insert((c.x, c.z), seen).is_some() {
                    self.again += 1;
                }
                return true;
            }
            ClientboundPlay::SectionBlocksUpdate(u) => {
                let chunk = (
                    i32::try_from(u.section >> 42).unwrap(),
                    i32::try_from(u.section << 22 >> 42).unwrap(),
                );
                let section = usize::try_from((u.section << 44 >> 44) + 4).unwrap();
                self.changed.insert(chunk, self.packets);
                let blocks = &mut self.chunks.get_mut(&chunk).unwrap().blocks[section];
                for v in u.changes {
                    let at = usize::try_from(v & 0xFFF).unwrap();
                    let (x, z, y) = (at >> 8, at >> 4 & 15, at & 15);
                    blocks[y << 8 | z << 4 | x] = u16::try_from(v >> 12).unwrap();
                }
                return true;
            }
            _ => {}
        }
        false
    }
}

/// The light data of a chunk packet or light update.
fn read_light(r: &mut Reader<'_>, light: &mut [Vec<Layer>; 2]) {
    let mut mask = || -> Vec<bool> {
        let size = usize::try_from(r.varint().unwrap()).unwrap();
        let bytes = r.take(size).unwrap();
        (0..SECTIONS + 2)
            .map(|i| bytes.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 == 1))
            .collect()
    };
    let (sky, block, no_sky, no_block) = (mask(), mask(), mask(), mask());
    for (layers, (full, empty)) in light.iter_mut().zip([(sky, no_sky), (block, no_block)]) {
        r.varint().unwrap();
        for (i, layer) in layers.iter_mut().enumerate() {
            if full[i] {
                let size = usize::try_from(r.varint().unwrap()).unwrap();
                *layer = Some(r.take(size).unwrap().to_vec());
            } else if empty[i] {
                *layer = Some(vec![0; 2048]);
            }
        }
    }
}

/// A server whose clients connect in memory.
struct Running {
    opener: VirtualOpener,
    handle: ServerHandle,
    thread: std::thread::JoinHandle<()>,
    dir: std::path::PathBuf,
}

impl Running {
    fn start(name: &str) -> Running {
        let dir = std::env::temp_dir().join(format!("soulshale-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.properties"), PROPERTIES).unwrap();
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        let mut builder = ServerBuilder::new(&dir);
        builder.network(false);
        // The packets on their way to the client count little beside those queued for it.
        builder.configure(|config| config.server.security.max_inbound_packets = 16);
        let server = builder.start().expect("server starts");
        Running {
            opener: server.virtual_opener().expect("network"),
            handle: server.handle(),
            thread: std::thread::spawn(move || {
                server.run();
            }),
            dir,
        }
    }

    /// Whether blocks, chunks or light are still to come for the player `name`.
    fn owes(&self, name: &str) -> bool {
        let name = name.to_owned();
        let (done, wait) = std::sync::mpsc::channel();
        self.handle.run_in_world(WorldId(0), move |w| {
            let level = w.level_mut();
            let out = level.output();
            let unsent = !out.changed.is_empty() || !out.block_entity_updates.is_empty();
            let mut players = level.entities.all_players();
            let player = players.find(|(_, p)| p.profile.name == name);
            let owes = player.is_none_or(|(_, player)| {
                let connection = &player.connection;
                let chunks = &connection.chunks;
                // The view reaches two chunks further at most.
                let around = -VIEW - 2..=VIEW + 2;
                chunks.view().is_none()
                    || chunks.has_waiting_changes()
                    || connection.sink.backlog().0 > 0
                    || around.clone().any(|x| {
                        around.clone().any(|z| {
                            let pos = ChunkPos::new(x, z);
                            chunks.is_pending(pos)
                                || level.chunks.relight_reaches(pos)
                                || level.chunks.light_stamp(pos) != 0
                        })
                    })
            });
            done.send(unsent || owes).unwrap();
        });
        wait.recv().unwrap()
    }

    fn stop(self) {
        self.handle.stop();
        self.thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_slow_client_stays_connected_and_ends_with_the_right_chunks() {
    let server = Running::start("edits");
    let mut editor = Client::join(&server, "Editor");
    let (packets, bytes) = (editor.packets, editor.bytes);
    // The client reads nothing meanwhile. The last round lets the light in again.
    let (one, other) = (
        block::OBSIDIAN.default_state(),
        block::NETHERRACK.default_state(),
    );
    let start = Instant::now();
    for (state, from) in [
        (one, -4),
        (other, -4),
        (one, -4),
        (other, -4),
        (BlockState::AIR, 0),
    ] {
        for x in -EDGE..=EDGE {
            let (done, wait) = std::sync::mpsc::channel();
            server.handle.run_in_world(WorldId(0), move |w| {
                for (z, y) in (-EDGE..=EDGE).flat_map(|z| (from..20).map(move |y| (z, y))) {
                    let chunk = ChunkPos::new(x, z);
                    let set = w
                        .level_mut()
                        .set_section_blocks(chunk, y, |_| Some(state.0));
                    assert!(set.is_some(), "the chunk is loaded");
                }
                done.send(()).unwrap();
            });
            wait.recv().unwrap();
        }
    }
    eprintln!("edits: {:?}", start.elapsed());
    editor.read_until_settled(&server);
    eprintln!(
        "{} packets, {} KiB, {} chunks again",
        editor.packets - packets,
        (editor.bytes - bytes) >> 10,
        editor.again
    );
    assert!(editor.again > 0, "the edit was too small to matter");

    let fresh = Client::join(&server, "Fresh");
    server.stop();
    let mut lit = 0;
    for (&(x, z), now) in &fresh.chunks {
        let Some(seen) = editor.chunks.get(&(x, z)) else {
            continue;
        };
        for (i, (a, b)) in seen.blocks.iter().zip(&now.blocks).enumerate() {
            assert!(a == b, "stale blocks in section {i} of chunk {x} {z}");
        }
        // The client lights the changes it got itself; what it got with chunk packets has to
        // come from the server.
        let own = (-1..=1).any(|dx| {
            (-1..=1).any(|dz| {
                editor
                    .changed
                    .get(&(x + dx, z + dz))
                    .is_some_and(|&n| n > seen.at)
            })
        });
        if own || seen.at <= packets {
            continue;
        }
        lit += 1;
        for (kind, (a, b)) in ["sky", "block"]
            .iter()
            .zip(seen.light.iter().zip(&now.light))
        {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                if let (Some(a), Some(b)) = (a, b) {
                    assert!(a == b, "stale {kind} light in layer {i} of chunk {x} {z}");
                }
            }
        }
    }
    assert!(lit > 0, "no chunk to compare the light of");
}

#[test]
fn a_slow_client_stays_connected_and_ends_with_the_right_signs() {
    /// Signs of a chunk: its two lowest layers of section 0.
    const SIGNS: usize = 512;
    let server = Running::start("signs");
    let edit = |edit: Box<dyn FnOnce(&mut soulshale_game::level::Level) + Send>| {
        let (done, wait) = std::sync::mpsc::channel();
        server.handle.run_in_world(WorldId(0), move |w| {
            edit(w.level_mut());
            done.send(()).unwrap();
        });
        wait.recv().unwrap();
        // The next change goes out with a later tick.
        std::thread::sleep(Duration::from_millis(60));
    };
    let chunks = || (-EDGE..=EDGE).flat_map(|x| (-EDGE..=EDGE).map(move |z| (x, z)));
    let mut editor = Client::join(&server, "Editor");
    edit(Box::new(move |level| {
        let sign = block::OAK_SIGN.default_state().0;
        for (x, z) in chunks() {
            let chunk = ChunkPos::new(x, z);
            let set = level.set_section_blocks(chunk, 0, |i| (i < SIGNS).then_some(sign));
            assert!(set.is_some(), "the chunk is loaded");
        }
    }));
    editor.read_until_settled(&server);
    // The client reads nothing meanwhile.
    for round in 0..8 {
        edit(Box::new(move |level| {
            for (x, z) in chunks() {
                for i in 0..i32::try_from(SIGNS).unwrap() {
                    let pos = soulshale_base::BlockPos::new(
                        x * 16 + (i & 15),
                        i >> 8,
                        z * 16 + (i >> 4 & 15),
                    );
                    let Some(BlockEntity::Sign(sign)) = level.block_entity_mut(pos) else {
                        panic!("no sign at {pos:?}");
                    };
                    for line in &mut sign.front.messages {
                        *line = Component::text(format!("{round} {pos:?} {}", "-".repeat(100)));
                    }
                    level.block_entity_changed(pos);
                }
            }
        }));
    }
    editor.read_until_settled(&server);
    assert!(editor.again > 0, "the edit was too small to matter");

    let fresh = Client::join(&server, "Fresh");
    server.stop();
    for (x, z) in chunks() {
        let (seen, now) = (&editor.chunks[&(x, z)].data, &fresh.chunks[&(x, z)].data);
        assert_eq!(now.len(), SIGNS);
        assert!(seen == now, "stale signs in chunk {x} {z}");
    }
}

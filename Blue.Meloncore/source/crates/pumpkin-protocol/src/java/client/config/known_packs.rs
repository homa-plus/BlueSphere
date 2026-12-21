use crate::ClientPacket;
use crate::KnownPack;
use crate::packet::MultiVersionJavaPacket;
use crate::ser::NetworkWriteExt;
use pumpkin_util::version::JavaMinecraftVersion;

pub struct CKnownPacks<'a> {
    pub known_packs: &'a [KnownPack<'a>],
}

impl MultiVersionJavaPacket for CKnownPacks<'_> {
    fn to_id(version: JavaMinecraftVersion) -> i32 {
        if version >= JavaMinecraftVersion::V_26_3 {
            15
        } else if version >= JavaMinecraftVersion::V_1_20_5 {
            14
        } else {
            11
        }
    }
}

impl<'a> CKnownPacks<'a> {
    #[must_use]
    pub const fn new(known_packs: &'a [KnownPack]) -> Self {
        Self { known_packs }
    }
}

impl ClientPacket for CKnownPacks<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        write.write_var_int(&crate::VarInt(self.known_packs.len() as i32))?;
        for pack in self.known_packs {
            pack.write(&mut write)?;
        }
        Ok(())
    }
}

use crate::ClientPacket;
use crate::Link;
use crate::packet::MultiVersionJavaPacket;
use crate::ser::NetworkWriteExt;
use pumpkin_util::version::JavaMinecraftVersion;

pub struct CConfigServerLinks<'a> {
    pub links: &'a [Link<'a>],
}

impl MultiVersionJavaPacket for CConfigServerLinks<'_> {
    fn to_id(version: JavaMinecraftVersion) -> i32 {
        if version < JavaMinecraftVersion::V_1_21 {
            -1
        } else if version >= JavaMinecraftVersion::V_26_3 {
            17
        } else {
            16
        }
    }
}

impl<'a> CConfigServerLinks<'a> {
    #[must_use]
    pub const fn new(links: &'a [Link<'a>]) -> Self {
        Self { links }
    }
}

impl ClientPacket for CConfigServerLinks<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        write.write_var_int(&crate::VarInt(self.links.len() as i32))?;
        for link in self.links {
            link.write(&mut write)?;
        }
        Ok(())
    }
}

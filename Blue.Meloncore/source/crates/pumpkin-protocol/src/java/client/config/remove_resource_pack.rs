use crate::ClientPacket;
use crate::packet::MultiVersionJavaPacket;
use crate::ser::NetworkWriteExt;
use pumpkin_util::version::JavaMinecraftVersion;

pub struct CConfigRemoveResourcePack<'a> {
    pub uuid: Option<&'a uuid::Uuid>,
}

impl MultiVersionJavaPacket for CConfigRemoveResourcePack<'_> {
    fn to_id(version: JavaMinecraftVersion) -> i32 {
        if version >= JavaMinecraftVersion::V_1_20_5 {
            8
        } else {
            6
        }
    }
}

impl<'a> CConfigRemoveResourcePack<'a> {
    #[must_use]
    pub const fn new(uuid: Option<&'a uuid::Uuid>) -> Self {
        Self { uuid }
    }
}

impl ClientPacket for CConfigRemoveResourcePack<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        if let Some(uuid) = self.uuid {
            write.write_bool(true)?;
            write.write_uuid(uuid)?;
        } else {
            write.write_bool(false)?;
        }
        Ok(())
    }
}

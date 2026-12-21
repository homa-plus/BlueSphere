use crate::ClientPacket;
use crate::codec::var_int::VarInt;
use crate::packet::MultiVersionJavaPacket;
use crate::ser::NetworkWriteExt;
use pumpkin_util::version::JavaMinecraftVersion;

pub struct CConfigCustomReportDetails<'a> {
    pub details: &'a [(&'a str, &'a str)],
}

impl MultiVersionJavaPacket for CConfigCustomReportDetails<'_> {
    fn to_id(version: JavaMinecraftVersion) -> i32 {
        if version >= JavaMinecraftVersion::V_26_3 {
            16
        } else if version >= JavaMinecraftVersion::V_1_20_5 {
            15
        } else {
            -1
        }
    }
}

impl<'a> CConfigCustomReportDetails<'a> {
    #[must_use]
    pub const fn new(details: &'a [(&'a str, &'a str)]) -> Self {
        Self { details }
    }
}

impl ClientPacket for CConfigCustomReportDetails<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        write.write_var_int(&VarInt(self.details.len() as i32))?;
        for (key, value) in self.details {
            write.write_string(key)?;
            write.write_string(value)?;
        }
        Ok(())
    }
}

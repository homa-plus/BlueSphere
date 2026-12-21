use crate::packet::MultiVersionJavaPacket;
use crate::{ClientPacket, ser::NetworkWriteExt};
use pumpkin_util::version::JavaMinecraftVersion;

pub struct CFeatureFlags<'a> {
    pub features: &'a [&'a str],
}

impl MultiVersionJavaPacket for CFeatureFlags<'_> {
    fn to_id(version: JavaMinecraftVersion) -> i32 {
        if version >= JavaMinecraftVersion::V_26_3 {
            13
        } else if version >= JavaMinecraftVersion::V_1_20_5 {
            12
        } else if version >= JavaMinecraftVersion::V_1_20_2 {
            8
        } else {
            -1
        }
    }
}

pub type CUpdateEnabledFeatures<'a> = CFeatureFlags<'a>;
pub type ClientboundUpdateEnabledFeaturesPacket<'a> = CFeatureFlags<'a>;

impl<'a> CFeatureFlags<'a> {
    #[must_use]
    pub const fn new(features: &'a [&'a str]) -> Self {
        Self { features }
    }
}

impl ClientPacket for CFeatureFlags<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        write.write_list(self.features, |write, feature| write.write_string(feature))?;
        Ok(())
    }
}

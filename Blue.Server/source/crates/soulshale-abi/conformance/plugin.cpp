/*
 * A plugin in C++ that offers placeholders `%cpp_...%`. `src/cheader.rs` compiles it to check that
 * `soulshale.h` is C++; the field `namespace` of the record is `namespace_` here.
 */

#include <cstddef>
#include <cstring>

#include "soulshale.h"

static_assert(offsetof(SoulPlaceholderSpec, namespace_) == 8, "the same place as in C");

namespace {

SoulStr str(const char *s) {
    return { reinterpret_cast<const uint8_t *>(s), std::strlen(s) };
}

extern "C" SoulStatus resolve(void *, const SoulUuid *, SoulStr params, const SoulByteSink *out) {
    out->write(out->state, { params.ptr, params.len });
    return SOUL_STATUS_OK;
}

extern "C" SoulStatus load(const SoulHostRoot *host, SoulPluginId plugin) {
    uint16_t minor = 0;
    const auto *services = static_cast<const SoulServices *>(host->interface(
        plugin, str(SOUL_SERVICES_NAME), SOUL_SERVICES_MAJOR, SOUL_SERVICES_MINOR, &minor));
    if (services == nullptr) {
        return SOUL_STATUS_UNSUPPORTED;
    }
    SoulPlaceholderSpec spec = {};
    spec.size = sizeof(spec);
    spec.namespace_ = str("cpp");
    spec.resolve = resolve;
    return services->placeholder_register(plugin, &spec);
}

} // namespace

extern "C" const SoulPluginInfo *soulshale_plugin_abi() {
    static SoulPluginInfo info = {};
    info.size = sizeof(info);
    info.abi_major = 1;
    info.panic_strategy = SOUL_PANIC_STRATEGY_UNWIND;
    info.load = load;
    return &info;
}

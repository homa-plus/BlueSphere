# Soulshale

A Minecraft: Java Edition server written in Rust. It aims to play exactly like Vanilla, and it is fast and light on memory. You do not need Java.

This image is Soulshale **{{version}}** for Minecraft **{{minecraft}}**, for `linux/amd64` and `linux/arm64`.

> **Beta.** Back up your worlds, and [report problems](https://github.com/hthoene/soulshale/issues).

## Start a server

```sh
docker run -d --name soulshale \
  -p 25565:25565 \
  -v soulshale-data:/data \
  -e SOULSHALE_EULA=true \
  --stop-timeout 60 \
  thoenehannes/soulshale
```

`SOULSHALE_EULA=true` means that you accept the [Minecraft EULA](https://aka.ms/MinecraftEULA).

**It works when** `docker logs soulshale` shows `Done (…)! For help, type "help"`. Then join `localhost` with Minecraft {{minecraft}}, or the address of your server.

**Your world is in the volume `soulshale-data`.** If you delete the volume, the world is gone.

## Docker Compose

```yaml
services:
  soulshale:
    image: thoenehannes/soulshale
    ports:
      - "25565:25565"
    environment:
      SOULSHALE_EULA: "true"
      SOULSHALE_MOTD: "My Soulshale server"
    volumes:
      - soulshale-data:/data
    stop_grace_period: 60s
    restart: unless-stopped

volumes:
  soulshale-data:
```

## Which tag?

| Tag | What you get | Moves to newer versions |
|---|---|---|
| `latest` | The newest release | Yes, also to a new Minecraft version |
| `beta` | The newest beta or release | Yes, also to a new Minecraft version |
| `mc{{minecraft}}-beta` | The newest build for Minecraft {{minecraft}} | Yes, but it stays on Minecraft {{minecraft}} |
| `{{version}}-mc{{minecraft}}` | Exactly this version | Never |

**Update:** back up the volume, run `docker pull thoenehannes/soulshale`, remove the container and start it again. The world stays in the volume.

## Settings

Everything is in `/data`: worlds, `server.properties`, `soulshale.toml` and `plugins/`. You can also set every key with an environment variable:

| Variable | What it does |
|---|---|
| `SOULSHALE_MOTD` | The text in the server list |
| `SOULSHALE_MAX_PLAYERS` | How many players can join |
| `SOULSHALE_VIEW_DISTANCE` | How far players see, in chunks |
| `SOULSHALE_BEDROCK__ENABLED=true` | Lets Bedrock players join. Also publish port `19132` as UDP and TCP. |

All settings: [configuration reference](https://github.com/hthoene/soulshale/blob/main/docs/configuration.md)

## Plugins

| Plugin | Folder |
|---|---|
| Native (`.soul`) | `/data/plugins/` |
| WebAssembly (`.wasm`) | `/data/plugins/wasm/` |
| Java plugins (`.jar`, beta) | `/data/plugins/` |

Then restart the container. The server sets up what the plugins need by itself. Find plugins at [soulshale.org/plugins](https://soulshale.org/plugins).

## Good to know

- The container runs as user `10001`. If you mount a folder of your own, that user must be able to write to it: `sudo chown -R 10001:10001 ./data`
- To put several servers behind one address, use [soulshale-proxy](https://hub.docker.com/r/thoenehannes/soulshale-proxy).

## Links

[Docker guide](https://docs.soulshale.org/guides/quick-start-docker) · [Website](https://soulshale.org) · [Benchmarks](https://soulshale.org/benchmarks) · [Source code](https://github.com/hthoene/soulshale) · [Discord](https://discord.soulshale.org)

Apache License 2.0. Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.

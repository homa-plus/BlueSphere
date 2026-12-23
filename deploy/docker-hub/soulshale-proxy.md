# Soulshale proxy

Puts several Minecraft servers behind one address. Players join once and switch between the servers with `/server`. Made for [Soulshale](https://hub.docker.com/r/thoenehannes/soulshale) servers.

This image is version **{{version}}** for Minecraft **{{minecraft}}**, for `linux/amd64` and `linux/arm64`. Use the same tag for the proxy and its servers.

> **Beta.** Please [report problems](https://github.com/hthoene/soulshale/issues).

## Start a proxy with two servers

Put these three files into an empty folder.

**1. `.env`** holds a secret that the proxy and the servers share. Make a long random one, for example with `openssl rand -hex 24`, and keep it private.

```sh
FORWARDING_SECRET=put-your-secret-here
```

**2. `proxy.toml`** names the servers. Settings you leave out keep their default.

```toml
bind = "0.0.0.0:25577"
try = ["lobby"]

[servers]
lobby = "lobby:25565"
survival = "survival:25565"
```

**3. `compose.yaml`** starts everything. `SOULSHALE_EULA: "true"` means that you accept the [Minecraft EULA](https://aka.ms/MinecraftEULA).

```yaml
services:
  proxy:
    image: thoenehannes/soulshale-proxy
    ports:
      - "25565:25577"
    environment:
      SOULSHALE_PROXY_SECRET: ${FORWARDING_SECRET:?set it in .env}
    volumes:
      - proxy:/data
      - ./proxy.toml:/data/proxy.toml:ro
    stdin_open: true
    tty: true
    depends_on: [lobby, survival]
    restart: unless-stopped

  lobby:
    image: thoenehannes/soulshale
    environment:
      SOULSHALE_EULA: "true"
      SOULSHALE_PROXY__VELOCITY_SECRET: ${FORWARDING_SECRET}
    volumes:
      - lobby:/data
    stop_grace_period: 60s
    restart: unless-stopped

  survival:
    image: thoenehannes/soulshale
    environment:
      SOULSHALE_EULA: "true"
      SOULSHALE_PROXY__VELOCITY_SECRET: ${FORWARDING_SECRET}
    volumes:
      - survival:/data
    stop_grace_period: 60s
    restart: unless-stopped

volumes:
  proxy:
  lobby:
  survival:
```

Then run `docker compose up -d`.

**It works when** `docker compose logs proxy` shows `Proxy listening on`. Join `localhost` with Minecraft {{minecraft}}, or the address of your server. You land in the lobby, and `/server survival` takes you to the other server.

Only the proxy has a published port, so nobody can go around it.

## Which tag?

| Tag | What you get | Moves to newer versions |
|---|---|---|
| `latest` | The newest release | Yes, also to a new Minecraft version |
| `beta` | The newest beta or release | Yes, also to a new Minecraft version |
| `mc{{minecraft}}-beta` | The newest build for Minecraft {{minecraft}} | Yes, but it stays on Minecraft {{minecraft}} |
| `{{version}}-mc{{minecraft}}` | Exactly this version | Never |

**Update:** back up the volumes, then run `docker compose pull && docker compose up -d`. Players have to join again.

## Good to know

- `/data` holds `proxy.toml` and the secret. The container runs as user `10001`.
- For Bedrock players, turn on `[bedrock]` in `proxy.toml` and publish its UDP port.

## Links

[Connect a proxy](https://docs.soulshale.org/guides/behind-a-proxy) · [All proxy settings](https://github.com/hthoene/soulshale/blob/main/docs/proxy.md) · [Source code](https://github.com/hthoene/soulshale) · [Discord](https://discord.soulshale.org)

Apache License 2.0. Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.

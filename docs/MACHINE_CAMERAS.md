# Machine cameras (Maschinenkameras)

Live pictures of 3D printers and other machines inside SolidWork. Open the window with
**Kameras** in Werkzeuge ▸ Fertigung, in the Slicer or in the CNC ribbon (group *Ausgabe*), or give
*Maschinenkameras ein/aus* a key in Einstellungen ▸ Tastenkürzel. Limits and the list of cameras are in
Einstellungen ▸ Maschinenkameras.

## Setting up a camera

*Kamera hinzufügen* leads through five steps:

1. **Gerät** – a machine or *Andere Kamera oder Maschine*. Every entry says how far it can be relied on.
2. **Verbindung** – the ways this device offers.
3. **Adresse** – address and sign-in. Unencrypted connections and default sign-ins have to be
   confirmed; nothing is contacted before that.
4. **Test** – connection and live picture are tested separately, each with its own result. A
   certificate no authority vouches for (all Bambu Lab printers) is shown with its fingerprint.
5. **Name** – names, highest rate, orientation, save.

SolidWork does not search the network for devices.

## What works, and how it was checked

*verifiziert*: tried against an implementation that is not ours. *experimentell*: built from
documentation and tested against a stand-in. **No camera or printer was available; nothing was
checked on a physical device.**

| Device / way | Level | Checked with |
|---|---|---|
| HTTP(S) live stream (MJPEG) | verifiziert | ffmpeg as the server |
| HTTP(S) single pictures (JPEG, PNG) | verifiziert | Python's `http.server` |
| RTSP / RTSPS, H.264 and H.265 | experimentell | stand-in server playing RTP packets, SDP and video made by ffmpeg |
| Klipper / Moonraker | experimentell | stand-in after the [Moonraker API](https://moonraker.readthedocs.io/en/latest/external_api/webcams/) |
| OctoPrint | experimentell | stand-in after the [OctoPrint API](https://docs.octoprint.org/en/main/api/settings.html) |
| Artillery M1 Pro | experimentell | stand-in with the camera entry of a published firmware image |
| Bambu Lab A1, A1 mini, A2L, P1P, P1S (TLS, port 6000) | experimentell | stand-in after [OpenBambuAPI](https://github.com/Doridian/OpenBambuAPI/blob/main/video.md) |
| Bambu Lab X1, X1C, X1E, P2S, P3C, X2D, H2, H3 (RTSPS, port 322) | experimentell | as RTSPS above |
| USB cameras (UVC) | experimentell | macOS: the list of cameras. The picture, Windows and Linux: not checked |
| WebRTC | derzeit nicht verfügbar | – |

### Artillery M1 Pro

A [published image of the firmware](https://github.com/TheDevMinerTV/Artillery-M1-Pro-rootfs) shows
Klipper with Moonraker on port 7125 and the camera `m1pro_webcam` at
`http://localhost:8080/webcam/?action=stream` (640×480, up to 15 pictures a second). The camera
service listens on the printer only, so the picture is reached through the printer's web server;
SolidWork tries ports 80 and 8078, then 8080. Users report 8078 (Fluidd) for some firmware versions, and later
ones are said to have closed it. Then there is **no reachable stream**: the machine test succeeds, the picture
test says so and names the ways out – a USB camera at this computer, a separate network camera, or a
community firmware (which can cost warranty and updates).

### Bambu Lab

The access is not documented by Bambu Lab and may change with a firmware. The two ways differ by model;
X1, P2 and H2 need *LAN Only Liveview* switched on at the printer. No cloud and no Bambu account is used.

### Not supported, and why

* **WebRTC**: needs ICE, DTLS and SRTP, a stack larger than everything here. The usual services offer
  the same picture in another way, which SolidWork uses by itself when Moonraker names them: go2rtc
  (`/api/stream.mjpeg?src=…`), MediaMTX (`rtsp://…:8554/…`), camera-streamer (`/stream`).
* **HLS, MJPEG over RTSP, RTP over UDP, VP8/VP9/AV1**: refused with a message.
* **Other makers' cloud or app-only cameras**: no documented local access. Use a bridge (go2rtc,
  MediaMTX) as *Andere Kamera*.
* **H.264/H.265 on Windows and Linux** need an installed `ffmpeg`; so do USB cameras there.
* **Sound, recording, PTZ**: not part of this.

## Privacy and security

* Pictures go straight from the camera to this computer. They are held in memory only, never written
  to disk or sent on.
* Connections are made only to the address the user entered. When a machine names a camera on
  another computer, SolidWork asks first. HTTP redirects to another host are refused.
* Passwords, access codes and API keys – also those typed as part of an address – are in the system's keychain
  (macOS Keychain, Windows Credential Manager, Secret Service on Linux) under
  *SolidWork Maschinenkameras*. Where there is none, they last until SolidWork ends. `settings.json` (entry
  `cameras`) has only addresses, names and consents. Removing a camera deletes its entry.
* Messages pass through `Fault::scrub`, which blacks out secrets; `Secret` cannot be printed. ffmpeg gets
  only the video, never an address or a password.
* TLS trusts the system's authorities, or exactly the one certificate the user confirmed. A changed
  certificate is refused until it is confirmed again.

The connection of the Slicer (*Netzwerkdrucker*) is separate and still keeps its key in `settings.json`.

## Load and stability

* Streams run only while the window is open and visible: at most *Gleichzeitig höchstens* of them
  (default 4), in full screen only that one. The main picture shows every picture, tiles 5 a second.
* Pictures that are not due are not unpacked. Decoding rests at least a third of the time and drops
  pictures instead of falling behind.
* A lost stream is tried again after 1, 2, 4, 8, 15, 30 and 60 s, then waits for *Neu verbinden*. Wrong
  passwords, unknown codecs and missing entries are not retried.
* The window shows the delay that can be measured (network round trip, processing). The camera's own
  delay, usually the largest part, cannot be measured from outside.

## Structure

```
app::machinecam, app::camwizard   window, settings page, setup
        │ sync(cameras, limit) ▲ Status
machcam::stream::Hub              one thread per camera: open, decode, publish, reconnect
        │ find() → Source
machcam::adapters                 one file per maker: how it is reached, where its stream is
        │
machcam::{http, mjpeg, rtsp, usb, decode}, net (TCP, TLS, stop), secret (keychain), url
```

A fault, even a panic, of one camera ends in its `Status` and nowhere else.

**A new maker**: a file in `src/machcam/adapters` that implements `Adapter` (name, methods with support
level, fields, `check`, `plain`, `test_machine`, `find`, `login`, `advice`), an `AdapterId`, a line in `ALL` and
`of`. A new kind of stream is a `Source` and a branch in `stream::Stream`.

### Dependencies

| Crate | Why | License | Platforms |
|---|---|---|---|
| `keyring` 4 | keychain; pure Rust on Linux (zbus), no `libdbus` needed | MIT / Apache-2.0 | macOS, Windows, Linux |
| `objc2-video-toolbox`, `-av-foundation`, `-core-media`, `-core-video` 0.3 | H.264/H.265 and USB cameras with the system's own code; same family as the window layer | Zlib / Apache-2.0 / MIT | macOS |

HTTP, MJPEG, RTSP and RTP are written here (`rustls`, `ring` and `image` were already in use): each is a few
hundred lines, needs no async runtime, and brings no codec with its patents and C toolchain.

## Tests

`cargo test --lib machcam`, `cargo test --lib app::machinecam app::camwizard`, `cargo test --test machine_cameras`
(servers on this computer; parts that need ffmpeg or Python are skipped without them). The round trip through the real
keychain runs only on request: `cargo test --test machine_cameras -- --ignored`. Scenes:
`FREO_DEMO=cams:<tiles|main|full|bad|empty|wizard0…4>`, `FREO_DEMO=cams:url=<address>` for a real stream.

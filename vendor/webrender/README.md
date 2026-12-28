# Modified copy of webrender 0.70.1

Original: <https://github.com/servo/webrender/tree/main/webrender>, under the MPL 2.0 license.

Some Intel drivers for Windows (seen with an HD Graphics 520, version 27.20.100.9416) end the whole
program while preparing the shader that draws `mix-blend-mode: multiply` with dual-source blending.
Pointing at a button of Wikipedia was enough. Here, this shader is never used: see
`from_mix_blend_mode` in `src/renderer/mod.rs`. The result is the same, with another shader.

Everything else is unchanged, apart from the tests and the documentation, left out. To be updated
along with Servo.

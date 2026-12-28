# Modified copy of servo-layout 0.9.0

Original: <https://github.com/servo/servo/tree/main/components/layout>, under the MPL 2.0 license.

Servo ignores `mask-image`. Many sites, Wikipedia among them, use it for their icons: a plain color
seen through a picture. They were displayed as squares. Here, such icons are drawn: see
`is_masked_color` in `display_list/mod.rs`, and `is_mask` in `display_list/background.rs`. The
setting that lets pages use masks is turned on in `layout_impl.rs`.

Masks over text, pictures or anything else are still ignored.

Everything else is unchanged, apart from the tests, left out. To be updated along with Servo.

# Modified copy of servo-constellation 0.9.0

Original: <https://github.com/servo/servo/tree/main/components/constellation>, under the MPL 2.0
license.

Servo ignores an address requested while another page is still on its way, without telling anyone.
A server that takes a minute to answer kept the tab for a minute. Here, the last request wins, as
in other browsers: see `load_url` in `constellation.rs`. The page being left cannot take the place of
an address asked by the user, or it could prevent them from leaving: see `from_embedder` in
`session_history.rs`.

Everything else is unchanged. To be updated along with Servo.

# Modified copy of servo-net 0.9.0

Original: <https://github.com/servo/servo/tree/main/components/net>, under the MPL 2.0 license.

Servo has no downloads: a page that turns out to be a file is replaced with an error message, while
the file keeps being received for nothing. Pages sent as attachments are even displayed, scripts
included. Here, the program gets such files instead, and the page is left alone: see `downloads.rs`,
used in two places in `http_loader.rs`.

Everything else is unchanged, apart from the tests, left out. To be updated along with Servo.

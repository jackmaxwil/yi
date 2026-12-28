---
version: 0.1640.0
raise: tests +41
raise: comments +2
raise: crate ai +26
raise: crate types +13
---

**A stream cut in an awkward place no longer loses what came before it.** A server that ends its
lines with a carriage return and a line feed could have a network chunk end between the two. The
line feed then read as a blank line, so the event was sent off before its data arrived, and a
Messages API turn failed on the empty event. The decoder now carries the carriage return over.

While a tool call streams, a cut inside `true`, `false`, `null` or a number such as `-1.5` dropped
every argument already finished. The unfinished value now reads as null, or is left off its list,
and the finished arguments stay.

Fixed sleeps slow down execution and still fail under load. Blind retry decorators mask root causes.

## What the rule reports

Reports `time.sleep`, `asyncio.sleep`, `@retry`/`@backoff` in Python production code, `page.waitForTimeout`/`cy.wait` in JS/TS, `time.Sleep` in Go, and fixed-duration `std::thread::sleep`/`tokio::time::sleep` in Rust.

## How to fix it

Await the real event, channel, socket, or readiness condition instead of sleeping a fixed duration.

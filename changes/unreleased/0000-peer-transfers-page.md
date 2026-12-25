---
section: Added
issues: [#0000]
---
- **A page that shows how transfers between instances are going** (#0000). Administration > Transfers draws this instance and its peers with the speed in each direction, lists every running transfer with its progress, speed, time left and the byte an interrupted one went on from, charts the last 15 minutes, and lists what waits, failed (with the reason) or arrived. It reads two new admin-only routes, `GET /api/v1/peers/transfers` and `GET /api/v1/peers/transfers/tasks`. Running transfers and the chart are kept in memory by each server process and start empty after a restart. The receiving side shows the name and the image or file of a transfer when the sender runs this release too.

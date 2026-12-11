---
heading: For someone deploying
title: "Added: goatbuilder import writes the one-page privileged review, and --approve signs it"
---

`goatbuilder import` now writes, beside the validation record, a review page
`<site>-<UTC time>.review.json` listing every privileged element of the
rebuilt site with why it is privileged, its checks and its indicators of
concern. One approver signs the whole page with `goatbuilder import ...
--approve <page> [--strike <id>,...]`, which writes and signs
`<page>.approval.json`. The approver must be on `goatnet_rebuild_approvers`,
must not have signed the extract and must not be on the page; struck elements
stay held; an approval is never overwritten (GB-681, ADR 1319 decision 10).

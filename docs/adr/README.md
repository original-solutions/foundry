# Architecture decision records

Each file in this folder is one decision, named `NNNN-<title>.md`. A new one takes the next free number on `main`.

The folder is the index. No ADR is listed in this file, so two pull requests that each add one do not conflict here.

To find the ADRs that govern a file, run `grep -l '<path>' docs/adr/*.md`, where `<path>` is the file's path from the repo root.

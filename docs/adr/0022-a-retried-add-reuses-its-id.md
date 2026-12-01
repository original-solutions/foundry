# 22. A retried project add reuses its project id

Status: accepted, 2026-12-01

## Context

An add whose answer came too late may still have created the project. A retry under a new id would create it twice.

## Decision

`FirstRepo`, `Projects` and `AddProjectForm` keep the id of an add that was refused or not answered. A retry with the same typed text goes under that id, so the daemon treats it as the same add. Changing the text makes a new id.

## Code

- `web/src/FirstRepo.tsx`: `FirstRepo`
- `web/src/Projects.tsx`: `Projects`
- `web/src/SettingsProjects.tsx`: `AddProjectForm`

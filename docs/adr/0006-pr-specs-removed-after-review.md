# Commit feature specs to the PR and remove them after review

## Context

Reviewers need the feature spec next to the code diff to check behavior and edge cases during pull request review. Keeping specs in the repository after merge leaves stale files that drift from the code as later changes land.

## Decision

1. Commit the feature spec to the pull request branch before review so reviewers can read and comment on it inline with the code.
2. Remove the spec file from the pull request branch after review finishes and before merge.

## Consequences

- Reviewers inspect the spec and the implementation in one pull request.
- The default branch stays free of outdated specs. Durable architecture decisions still go in `docs/adr/`.
- The spec remains readable in the pull request commit history after removal.

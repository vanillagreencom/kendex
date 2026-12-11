# Adopt consumer refresh

Run when installing or updating the shared refresh caller in a consumer repository. Kendex itself uses its build-bound lock workflow.

1. Read [Caller adoption contract](../references/adoption.md#caller-adoption-contract) and [Adoption and file ownership](../references/adoption.md#adoption-and-file-ownership).
2. Check the account's entitlement. Install the selected GitHub App and provision the environment under the caller adoption contract. Remove outside copies of the fixed secret names before adoption.
3. From the consumer root, after installing the skill, set `KENDEX_RELEASE` to a kendex checkout at the installed release tag. Run the adopter.

   ```bash
   "$KENDEX_RELEASE/refresh/adopt-refresh.sh"
   ```

4. Verify and stage the adopted files after the adopter succeeds.

   ```bash
   kendex verify --scope project
   git add -A
   ```

5. Commit the workflow and the inventory removal with the installed skill.

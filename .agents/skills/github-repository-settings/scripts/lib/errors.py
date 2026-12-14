"""Failure types.

Every raised failure here fails a run. The clean unconfigured successor record
warns readers that the standalone spelling is a compatibility alias.

`InputError` is the input-side family — a value this package will not render.
`Finding` is the validator-side one, and it carries the validator's own
identity, which § Controls requires a control to assert on.
"""


class BotInstructionsError(Exception):
    """Base for every failure this package raises.

    `key` is the first word of the refusal record the command line prints,
    and it is what a caller matches on. It belongs to the family rather than
    to a call site: the family is what decides whether a run could not read
    its inputs, could not use the spec, or found the tree wanting.
    """

    key = "error"
    # The record's value. Left unset, the command line decides from the
    # family and from `from_spec`, which the spec reader sets on its way out.
    subject = None
    from_spec = False
    # A second record the command line prints under the first, or None.
    attestation = None


class SpecError(BotInstructionsError):
    """The spec copy is unusable: no doctrine, a broken table."""

    key = "spec"


class InputError(BotInstructionsError):
    """A read input is missing, unparseable, or refused."""

    key = "input"


class SourceUnavailable(InputError):
    """An input this run needs could not be read, and the reason is not absence.

    **A source that cannot answer raises; only a definite empty answer returns
    empty.** A reader that answers "nothing found" when it means "I could not
    tell" makes every validator above it report a clean pass on a repo nobody
    checked. Names the failing command and what it said.
    """

    key = "source"

    def __init__(self, what, detail):
        super().__init__(f"{what}: {detail}")


class ManifestError(InputError):
    """The resolved install manifest is missing, unparseable, or declares no
    install. Its own type, so the run can attribute it to
    `exclusion-consistency` rather than matching on the message text."""

    key = "manifest"


class Unconfigured(InputError):
    """The resolved manifest declares no `[bot-instructions]` table, and
    nothing is left to judge: `validators.md` § `orphan` is the condition.

    `Context.config` holds this empty state after the orphan scan. Render and
    check succeed with its record; JSON checks report no owned files.
    Adopt raises it as a refusal because there is no configured set to own.
    The subject is the manifest that was read. The attestation says the
    orphan scan ran and found nothing; a copy older than that scan reports
    the refusal without it.
    """

    key = "unconfigured"
    attestation = "renders=none"

    def __init__(self, manifest):
        self.subject = manifest
        super().__init__(self.advice("this package"))

    def advice(self, name):
        return (f"{self.subject} declares no [bot-instructions] table, so there is nothing to "
                f"render or check. Add the table to configure {name}, or remove it")

    def clean_lines(self, *, successor, staged):
        def record(name):
            return (f"{name}: {self.key}={self.subject}", f"{name}: {self.attestation}")

        legacy = record("bot-instructions")
        if not successor:
            return (*legacy, str(self))
        advice = self.advice("GitHub repository settings")
        # Released commit-guards matches the first two lines of a staged check.
        if staged:
            return (*legacy, advice)
        # Released hosted refresh matches the old keyed line anywhere in the
        # stream. Keep the compatibility pair until the next major release.
        return (*record("github-repository-settings"), *legacy,
                "Warning: read the github-repository-settings record instead of bot-instructions.",
                advice)


class RenderError(BotInstructionsError):
    """A render could not produce bytes, or a write phase failed."""

    key = "render"


class OutputModeRequired(InputError):
    """A configured repository needs the launcher's explicit output mode."""

    key = "setting"
    subject = "GITHUB_STANDARD_BOT_REVIEW"


class Finding(BotInstructionsError):
    """One validator rejection.

    `validator` is the validator's own name as `validators.md` spells it, and
    it is what a control asserts on.
    """

    def __init__(self, validator, message, path=None):
        self.validator = validator
        self.message = message
        self.path = path
        where = f" [{path}]" if path else ""
        super().__init__(f"{validator}: {message}{where}")


class ValidationFailed(BotInstructionsError):
    """One or more findings. Carries every finding, not just the first.

    `report` is what the verb had already produced when the findings were
    raised, and the command line prints it before the findings record. `adopt`
    is the caller: its report IS its output — what each file held, and which
    markdown files that content points at — and dropping it because the same
    run also has something to report would lose the only copy.
    """

    def __init__(self, findings, report=()):
        self.findings = list(findings)
        self.report = list(report)
        body = "\n".join(f"  {f}" for f in self.findings)
        super().__init__(f"{len(self.findings)} finding(s):\n{body}")

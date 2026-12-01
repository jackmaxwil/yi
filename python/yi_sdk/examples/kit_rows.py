"""Every bot record row on one pull request, read with yi_sdk.kit's transport and ledger."""
import sys

from yi_sdk.kit import forge, ledger


def rows(number, repo="apex/yi", transport=forge.api):
    """(kind, fields) of each row on pull request `number`; forge.Unanswered when a page is no listing."""
    page = lambda method, url, body: forge.listed(transport(method, url, body, timeout=30), f"#{number}'s comments")
    comments = forge.paged(page, f"repos/{repo}/issues/{number}/comments?x=1")
    return [row for comment in comments for row in ledger.found(comment["body"])]


if __name__ == "__main__":
    for kind, fields in rows(int(sys.argv[1])):
        print(kind, fields)

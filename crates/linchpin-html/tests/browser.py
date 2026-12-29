"""Verify unstyled conversation fragments in Chromium.

Run after `cargo run --offline --locked -p linchpin-html --example conversation > /tmp/conversation.html`:
`uv run --offline --no-project --with playwright python crates/linchpin-html/tests/browser.py /tmp/conversation.html`.
"""
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright

html = Path(sys.argv[1]).read_text()
chromium = next(Path.home().glob('.cache/ms-playwright/*/chrome-headless-shell-linux64/chrome-headless-shell'))
with sync_playwright() as playwright:
    browser = playwright.chromium.launch(executable_path=str(chromium))
    page = browser.new_page()
    page.set_content(html)
    assert page.locator('style,link,script,[style],[class]').count() == 0
    assert page.get_by_role('region', name='Draft').inner_text().endswith('<script>literal</script>')
    assert page.get_by_role('progressbar', name='Generating').count() == 1
    assert page.get_by_role('status').inner_text() == 'Working'
    assert page.get_by_role('group', name='Rate this answer').count() == 1
    assert page.get_by_role('button', name='Retry').is_disabled()
    assert page.get_by_role('button', name='Incomplete').is_disabled()
    assert page.get_by_role('combobox', name='Model').input_value() == 'demo'
    assert page.get_by_role('option', name='Unavailable model').is_disabled()
    page.keyboard.press('Tab')
    assert page.get_by_role('button', name='Open source 1').evaluate('(e) => document.activeElement === e')
    page.keyboard.press('Tab')
    assert page.get_by_role('textbox', name='Question').evaluate('(e) => document.activeElement === e')
    page.keyboard.press('Tab')
    assert page.get_by_role('combobox', name='Model').evaluate('(e) => document.activeElement === e')
    page.keyboard.press('Tab')
    assert page.get_by_role('button', name='Stop').evaluate('(e) => document.activeElement === e')
    page.keyboard.press('Tab')
    assert page.get_by_role('button', name='Helpful').evaluate('(e) => document.activeElement === e')
    page.evaluate('''() => document.querySelector('form').addEventListener('submit', event => {
      event.preventDefault(); window.sent = [event.submitter.name, event.submitter.value];
    })''')
    page.keyboard.press('Enter')
    assert page.evaluate('window.sent') == ['feedback', 'helpful']
    page.get_by_role('button', name='Open source 1').click()
    assert page.evaluate('window.sent') == ['action', 'source-1']
    for size in (15, 21):
        page.add_style_tag(content=f'[data-chat] {{ font-size: {size}px }}')
        assert all(value == f'{size}px' for value in page.locator('[data-chat]').evaluate_all(
            '(nodes) => nodes.map(node => getComputedStyle(node).fontSize)'))
    tree = page.locator('main').aria_snapshot()
    assert 'textbox "Question"' in tree and 'combobox "Model"' in tree and 'progressbar "Generating"' in tree
    print('Browser passed keyboard, names, disabled controls, host actions and two styles')
    browser.close()

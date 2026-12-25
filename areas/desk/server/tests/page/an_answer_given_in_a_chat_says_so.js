// Beside the verdict, on the sheet and in an older round: never as if it were pressed here.
const answer = {verdict: 'accept', options: [], comment: '', by: 'Robin', at: '2026-12-25T10:00:00Z', via: 'ChatGPT'};
const ask = {id: 'L1', title: 'This?', status: 'answered', round: 2, answer, history: [{round: 1, title: 'That?', status: 'answered', answer}]};
for (const shown of [gradeHTML(ask), roundHistory(ask)]) {
  if (!shown.includes('(on ChatGPT)')) throw new Error(shown);
}
const here = {...ask, answer: {...answer, via: undefined}};
if (gradeHTML(here).includes('(on')) throw new Error(gradeHTML(here));

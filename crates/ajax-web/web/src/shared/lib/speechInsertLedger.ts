export type SpeechInsert = {
  text: string;
  bracketed: boolean;
};

export function undoPayload(records: readonly SpeechInsert[]): string {
  const charCount = records.reduce((sum, record) => sum + record.text.length, 0);
  return "\x7f".repeat(charCount);
}

export function clearSpeechInserts(records: SpeechInsert[]): void {
  records.length = 0;
}

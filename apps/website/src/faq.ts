import { liveProtocolCount, readingCoverage, readingCoveragePercent } from './coverage';
import { platforms } from './platforms';

export const questions = [
  {
    question: 'Is Blerivo free?',
    answer: 'Yes. Blerivo is open source under Apache-2.0, so you can use it in commercial products at no cost.',
  },
  {
    question: 'Which watch platforms does Blerivo speak?',
    answer: `${platforms.length} OEM watch protocols have a sync session in the Rust core. Together they sync ${readingCoverage.synced} of the ${readingCoverage.recorded} readings those protocols record, about ${readingCoveragePercent}%, from steps and sleep to blood pressure and stored ECG. ${liveProtocolCount} of them also stream live readings, such as heart rate, SpO2 and ECG. The docs list what each one syncs and streams, and what the rest waits on.`,
  },
  {
    question: 'Does Blerivo handle the Bluetooth?',
    answer:
      'No. Sessions are sans-IO: your app performs each Bluetooth request a session returns and reports what happened, and the session says what to send next and turns the replies into readings.',
  },
  {
    question: 'Is Blerivo affiliated with Noise, boAt or Fire-Boltt?',
    answer:
      'No. Blerivo is an independent open-source project. Brand and platform names on this site describe compatibility only.',
  },
  {
    question: 'How are the protocols written?',
    answer:
      'Clean-room only: from protocol descriptions, traffic recorded on our own devices and published specifications. No vendor code, decompiled sources or GPL code goes in.',
  },
  {
    question: 'Which languages can I use?',
    answer:
      'Kotlin, Swift, Flutter and React Native SDKs are generated from the one Rust core. None is on a package registry yet, so build them from the repository.',
  },
  {
    question: 'Where will Blerivo Cloud run?',
    answer: 'On infrastructure in India. It is not available yet, and the open-source core stays free to self-host.',
  },
];

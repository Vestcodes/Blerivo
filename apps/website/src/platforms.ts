export type Coverage = 'several' | 'fewer' | 'pairing';

export interface Platform {
  name: string;
  foundIn: string;
  syncs: string[];
  coverage: Coverage;
  note?: string;
}

const iosCannotReadAddress = 'needs the watch’s Bluetooth address, which iOS cannot read';

export const platforms: Platform[] = [
  {
    name: 'Moyoung V2',
    foundIn: 'many Fire-Boltt, Noise, Boult and Zebronics watches',
    syncs: ['Sleep', 'Steps', 'Heart rate', 'SpO2', 'Blood pressure'],
    coverage: 'several',
  },
  {
    name: 'KaHa',
    foundIn: 'many boAt watches',
    syncs: ['Steps', 'Sleep', 'Heart rate', 'Skin temperature', 'SpO2'],
    coverage: 'several',
  },
  {
    name: 'SMA',
    foundIn: 'boAt Wave, Lunar, Ultima and other lines',
    syncs: ['Steps', 'Heart rate', 'Blood pressure', 'Temperature', 'SpO2'],
    coverage: 'several',
  },
  {
    name: 'ZH NavPlus',
    foundIn: 'many older Noise watches',
    syncs: ['Steps', 'Sleep', 'Heart rate', 'SpO2', 'Temperature', 'Blood pressure'],
    coverage: 'several',
  },
  {
    name: 'QC ring',
    foundIn: 'the boAt Smart Ring Active and other QRing rings',
    syncs: ['Steps', 'Sleep', 'Heart rate', 'Temperature', 'SpO2'],
    coverage: 'several',
  },
  {
    name: 'RT-Thread',
    foundIn: 'NoiseFit’s “dfuture” watches',
    syncs: ['Steps', 'Heart rate', 'SpO2', 'Sleep'],
    coverage: 'several',
  },
  {
    name: 'EastApex',
    foundIn: 'boAt Leap Call, Storm Call, Wave Call and others',
    syncs: ['Sleep', 'Steps', 'Heart rate', 'SpO2'],
    coverage: 'several',
    note: `Binding a new watch ${iosCannotReadAddress}.`,
  },
  {
    name: 'IDO V3',
    foundIn: 'Noise ColorFit Pro watches, NoiseFit Assist and boAt ProGear',
    syncs: ['Sleep'],
    coverage: 'fewer',
  },
  {
    name: 'TouchGui',
    foundIn: 'Noise Evolve 2, ColorFit Pulse 2 and other NoiseFit “evolve” watches',
    syncs: ['Steps', 'Sleep', 'SpO2'],
    coverage: 'fewer',
  },
  {
    name: 'FitCloud',
    foundIn: 'some Noise, boAt and Boult watches',
    syncs: ['Heart rate', 'SpO2', 'Steps'],
    coverage: 'fewer',
    note: `The session ${iosCannotReadAddress}.`,
  },
  {
    name: 'Wiiteer',
    foundIn: 'Fire-Boltt watches paired with the Fire-Boltt Fit app',
    syncs: ['Steps', 'Heart rate', 'SpO2'],
    coverage: 'fewer',
  },
  {
    name: 'YC/UTE',
    foundIn: 'boAt GloryFit and Crossbeats SmartFit watches',
    syncs: ['Steps', 'Heart rate', 'SpO2'],
    coverage: 'fewer',
  },
  {
    name: 'J-Style 1860',
    foundIn: 'the boAt Wanderer',
    syncs: ['Steps', 'Spot heart rate', 'SpO2'],
    coverage: 'fewer',
  },
  {
    name: 'ZH Berry',
    foundIn: 'ZH Berry watches and rings',
    syncs: ['Steps', 'Sleep', 'Heart rate', 'SpO2', 'Stress'],
    coverage: 'several',
    note: 'Watches are Android only, over classic Bluetooth; rings use BLE.',
  },
  {
    name: 'ZH Apricot',
    foundIn: 'many Noise watches',
    syncs: ['Steps', 'Sleep', 'Heart rate', 'SpO2', 'Stress', 'Temperature'],
    coverage: 'several',
  },
  {
    name: 'Noise_Wear',
    foundIn: 'watches on Noise’s own protocol',
    syncs: ['Health history'],
    coverage: 'fewer',
  },
  {
    name: 'Ryeex',
    foundIn: 'NoiseFit’s Ryeex Wear watches',
    syncs: ['Health history'],
    coverage: 'fewer',
    note: `A first bind ${iosCannotReadAddress}.`,
  },
  {
    name: 'Appscomm',
    foundIn: 'NoiseFit’s Hybrid, ColorFit Nav and ColorFit Vision watches',
    syncs: ['Pairing', 'Clock'],
    coverage: 'pairing',
  },
  {
    name: 'Creek',
    foundIn: 'NoiseFit’s “creek” watches',
    syncs: ['Pairing', 'Clock'],
    coverage: 'pairing',
  },
];

export const coverageGroups: { coverage: Coverage; title: string }[] = [
  { coverage: 'several', title: 'Several readings' },
  { coverage: 'fewer', title: 'Fewer readings' },
  { coverage: 'pairing', title: 'Pairing and clock only, for now' },
];

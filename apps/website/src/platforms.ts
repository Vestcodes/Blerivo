export interface Platform {
  name: string;
  foundIn: string;
  decodes: string[];
}

export const platforms: Platform[] = [
  {
    name: 'Moyoung V2',
    foundIn: 'many Fire-Boltt, Noise, Boult and Zebronics watches',
    decodes: ['Identify from advertisement', 'Set the time', 'Steps', 'Heart rate', 'Sleep', 'SpO2'],
  },
  {
    name: 'KaHa',
    foundIn: 'many boAt watches',
    decodes: ['Session and clock', 'Steps', 'Heart rate', 'Sleep', 'SpO2 and skin temperature', 'Stress history'],
  },
  {
    name: 'SMA',
    foundIn: 'boAt Wave, Lunar, Ultima and other lines',
    decodes: ['Bind and log in', 'Set the time', 'Activity history', 'Heart-rate history', 'Sleep history'],
  },
  {
    name: 'EastApex',
    foundIn: 'boAt Leap Call, Storm Call, Wave Call and others',
    decodes: ['Bind and set the time', 'Watch events', 'User profile', 'History uploads', 'Sleep'],
  },
  {
    name: 'IDO V3',
    foundIn: 'Noise ColorFit Pro and boAt ProGear watches',
    decodes: ['Bind and set the time', 'Heart rate and HRV', 'SpO2 and stress', 'Blood pressure', 'Sleep', 'Activity and workouts'],
  },
  {
    name: 'FitCloud',
    foundIn: 'some Noise, boAt and Boult watches',
    decodes: ['Bind and set up', 'Live measurements', 'History transfer', 'Heart rate', 'Sleep'],
  },
  {
    name: 'Wiiteer',
    foundIn: 'Fire-Boltt watches paired with the Fire-Boltt Fit app',
    decodes: ['Set up the watch', 'Live values', 'Activity', 'Heart rate', 'Sleep', 'SpO2'],
  },
  {
    name: 'ZH Apricot',
    foundIn: 'many Noise watches',
    decodes: ['Binding and battery', 'Set the time', 'Daily activity', 'Sleep', 'Heart rate'],
  },
  {
    name: 'ZH NavPlus',
    foundIn: 'many older Noise watches',
    decodes: ['Bind and set the clock', 'Steps', 'Sleep', 'Heart rate', 'Spot readings'],
  },
];

export const platformNames = new Intl.ListFormat('en', { type: 'conjunction' }).format(
  platforms.map((platform) => platform.name),
);

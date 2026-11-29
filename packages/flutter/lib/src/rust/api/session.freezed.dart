// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint, type=warning, deprecated_member_use, deprecated_member_use_from_same_package
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'session.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// GENERATED CODE - DO NOT MODIFY BY HAND
// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$Event {





@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'Event()';
}


}




/// Adds pattern-matching-related methods to [Event].
extension EventPatterns on Event {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( Event_Connected value)?  connected,TResult Function( Event_Subscribed value)?  subscribed,TResult Function( Event_Read value)?  read,TResult Function( Event_Notified value)?  notified,TResult Function( Event_Written value)?  written,TResult Function( Event_MtuChanged value)?  mtuChanged,required TResult orElse(),}){
final _that = this;
switch (_that) {
case Event_Connected() when connected != null:
return connected(_that);case Event_Subscribed() when subscribed != null:
return subscribed(_that);case Event_Read() when read != null:
return read(_that);case Event_Notified() when notified != null:
return notified(_that);case Event_Written() when written != null:
return written(_that);case Event_MtuChanged() when mtuChanged != null:
return mtuChanged(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( Event_Connected value)  connected,required TResult Function( Event_Subscribed value)  subscribed,required TResult Function( Event_Read value)  read,required TResult Function( Event_Notified value)  notified,required TResult Function( Event_Written value)  written,required TResult Function( Event_MtuChanged value)  mtuChanged,}){
final _that = this;
switch (_that) {
case Event_Connected():
return connected(_that);case Event_Subscribed():
return subscribed(_that);case Event_Read():
return read(_that);case Event_Notified():
return notified(_that);case Event_Written():
return written(_that);case Event_MtuChanged():
return mtuChanged(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( Event_Connected value)?  connected,TResult? Function( Event_Subscribed value)?  subscribed,TResult? Function( Event_Read value)?  read,TResult? Function( Event_Notified value)?  notified,TResult? Function( Event_Written value)?  written,TResult? Function( Event_MtuChanged value)?  mtuChanged,}){
final _that = this;
switch (_that) {
case Event_Connected() when connected != null:
return connected(_that);case Event_Subscribed() when subscribed != null:
return subscribed(_that);case Event_Read() when read != null:
return read(_that);case Event_Notified() when notified != null:
return notified(_that);case Event_Written() when written != null:
return written(_that);case Event_MtuChanged() when mtuChanged != null:
return mtuChanged(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( List<Characteristic> characteristics)?  connected,TResult Function( Characteristic characteristic)?  subscribed,TResult Function( Characteristic characteristic,  Uint8List value)?  read,TResult Function( Characteristic characteristic,  Uint8List value)?  notified,TResult Function( Characteristic characteristic)?  written,TResult Function( int mtu)?  mtuChanged,required TResult orElse(),}) {final _that = this;
switch (_that) {
case Event_Connected() when connected != null:
return connected(_that.characteristics);case Event_Subscribed() when subscribed != null:
return subscribed(_that.characteristic);case Event_Read() when read != null:
return read(_that.characteristic,_that.value);case Event_Notified() when notified != null:
return notified(_that.characteristic,_that.value);case Event_Written() when written != null:
return written(_that.characteristic);case Event_MtuChanged() when mtuChanged != null:
return mtuChanged(_that.mtu);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( List<Characteristic> characteristics)  connected,required TResult Function( Characteristic characteristic)  subscribed,required TResult Function( Characteristic characteristic,  Uint8List value)  read,required TResult Function( Characteristic characteristic,  Uint8List value)  notified,required TResult Function( Characteristic characteristic)  written,required TResult Function( int mtu)  mtuChanged,}) {final _that = this;
switch (_that) {
case Event_Connected():
return connected(_that.characteristics);case Event_Subscribed():
return subscribed(_that.characteristic);case Event_Read():
return read(_that.characteristic,_that.value);case Event_Notified():
return notified(_that.characteristic,_that.value);case Event_Written():
return written(_that.characteristic);case Event_MtuChanged():
return mtuChanged(_that.mtu);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( List<Characteristic> characteristics)?  connected,TResult? Function( Characteristic characteristic)?  subscribed,TResult? Function( Characteristic characteristic,  Uint8List value)?  read,TResult? Function( Characteristic characteristic,  Uint8List value)?  notified,TResult? Function( Characteristic characteristic)?  written,TResult? Function( int mtu)?  mtuChanged,}) {final _that = this;
switch (_that) {
case Event_Connected() when connected != null:
return connected(_that.characteristics);case Event_Subscribed() when subscribed != null:
return subscribed(_that.characteristic);case Event_Read() when read != null:
return read(_that.characteristic,_that.value);case Event_Notified() when notified != null:
return notified(_that.characteristic,_that.value);case Event_Written() when written != null:
return written(_that.characteristic);case Event_MtuChanged() when mtuChanged != null:
return mtuChanged(_that.mtu);case _:
  return null;

}
}

}

/// @nodoc


class Event_Connected extends Event {
  const Event_Connected({required  List<Characteristic> characteristics}): _characteristics = characteristics,super._();
  

 final  List<Characteristic> _characteristics;
 List<Characteristic> get characteristics {
  if (_characteristics is EqualUnmodifiableListView) return _characteristics;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_characteristics);
}





@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event_Connected&&const DeepCollectionEquality().equals(other.characteristics, _characteristics));
}


@override
int get hashCode {
    return Object.hash(runtimeType,const DeepCollectionEquality().hash(_characteristics));
}

@override
String toString() {
    return 'Event.connected(characteristics: $characteristics)';
}


}




/// @nodoc


class Event_Subscribed extends Event {
  const Event_Subscribed({required this.characteristic}): super._();
  

 final  Characteristic characteristic;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event_Subscribed&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic);
}

@override
String toString() {
    return 'Event.subscribed(characteristic: $characteristic)';
}


}




/// @nodoc


class Event_Read extends Event {
  const Event_Read({required this.characteristic, required this.value}): super._();
  

 final  Characteristic characteristic;
 final  Uint8List value;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event_Read&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic)&&const DeepCollectionEquality().equals(other.value, value));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic,const DeepCollectionEquality().hash(value));
}

@override
String toString() {
    return 'Event.read(characteristic: $characteristic, value: $value)';
}


}




/// @nodoc


class Event_Notified extends Event {
  const Event_Notified({required this.characteristic, required this.value}): super._();
  

 final  Characteristic characteristic;
 final  Uint8List value;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event_Notified&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic)&&const DeepCollectionEquality().equals(other.value, value));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic,const DeepCollectionEquality().hash(value));
}

@override
String toString() {
    return 'Event.notified(characteristic: $characteristic, value: $value)';
}


}




/// @nodoc


class Event_Written extends Event {
  const Event_Written({required this.characteristic}): super._();
  

 final  Characteristic characteristic;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event_Written&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic);
}

@override
String toString() {
    return 'Event.written(characteristic: $characteristic)';
}


}




/// @nodoc


class Event_MtuChanged extends Event {
  const Event_MtuChanged({required this.mtu}): super._();
  

 final  int mtu;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Event_MtuChanged&&(identical(other.mtu, mtu) || other.mtu == mtu));
}


@override
int get hashCode {
    return Object.hash(runtimeType,mtu);
}

@override
String toString() {
    return 'Event.mtuChanged(mtu: $mtu)';
}


}




/// @nodoc
mixin _$Request {





@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Request);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'Request()';
}


}




/// Adds pattern-matching-related methods to [Request].
extension RequestPatterns on Request {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( Request_Subscribe value)?  subscribe,TResult Function( Request_Read value)?  read,TResult Function( Request_Write value)?  write,TResult Function( Request_RequestMtu value)?  requestMtu,TResult Function( Request_Pause value)?  pause,required TResult orElse(),}){
final _that = this;
switch (_that) {
case Request_Subscribe() when subscribe != null:
return subscribe(_that);case Request_Read() when read != null:
return read(_that);case Request_Write() when write != null:
return write(_that);case Request_RequestMtu() when requestMtu != null:
return requestMtu(_that);case Request_Pause() when pause != null:
return pause(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( Request_Subscribe value)  subscribe,required TResult Function( Request_Read value)  read,required TResult Function( Request_Write value)  write,required TResult Function( Request_RequestMtu value)  requestMtu,required TResult Function( Request_Pause value)  pause,}){
final _that = this;
switch (_that) {
case Request_Subscribe():
return subscribe(_that);case Request_Read():
return read(_that);case Request_Write():
return write(_that);case Request_RequestMtu():
return requestMtu(_that);case Request_Pause():
return pause(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( Request_Subscribe value)?  subscribe,TResult? Function( Request_Read value)?  read,TResult? Function( Request_Write value)?  write,TResult? Function( Request_RequestMtu value)?  requestMtu,TResult? Function( Request_Pause value)?  pause,}){
final _that = this;
switch (_that) {
case Request_Subscribe() when subscribe != null:
return subscribe(_that);case Request_Read() when read != null:
return read(_that);case Request_Write() when write != null:
return write(_that);case Request_RequestMtu() when requestMtu != null:
return requestMtu(_that);case Request_Pause() when pause != null:
return pause(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( Characteristic characteristic)?  subscribe,TResult Function( Characteristic characteristic)?  read,TResult Function( Characteristic characteristic,  Uint8List value,  bool withResponse)?  write,TResult Function( int mtu)?  requestMtu,TResult Function( int milliseconds)?  pause,required TResult orElse(),}) {final _that = this;
switch (_that) {
case Request_Subscribe() when subscribe != null:
return subscribe(_that.characteristic);case Request_Read() when read != null:
return read(_that.characteristic);case Request_Write() when write != null:
return write(_that.characteristic,_that.value,_that.withResponse);case Request_RequestMtu() when requestMtu != null:
return requestMtu(_that.mtu);case Request_Pause() when pause != null:
return pause(_that.milliseconds);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( Characteristic characteristic)  subscribe,required TResult Function( Characteristic characteristic)  read,required TResult Function( Characteristic characteristic,  Uint8List value,  bool withResponse)  write,required TResult Function( int mtu)  requestMtu,required TResult Function( int milliseconds)  pause,}) {final _that = this;
switch (_that) {
case Request_Subscribe():
return subscribe(_that.characteristic);case Request_Read():
return read(_that.characteristic);case Request_Write():
return write(_that.characteristic,_that.value,_that.withResponse);case Request_RequestMtu():
return requestMtu(_that.mtu);case Request_Pause():
return pause(_that.milliseconds);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( Characteristic characteristic)?  subscribe,TResult? Function( Characteristic characteristic)?  read,TResult? Function( Characteristic characteristic,  Uint8List value,  bool withResponse)?  write,TResult? Function( int mtu)?  requestMtu,TResult? Function( int milliseconds)?  pause,}) {final _that = this;
switch (_that) {
case Request_Subscribe() when subscribe != null:
return subscribe(_that.characteristic);case Request_Read() when read != null:
return read(_that.characteristic);case Request_Write() when write != null:
return write(_that.characteristic,_that.value,_that.withResponse);case Request_RequestMtu() when requestMtu != null:
return requestMtu(_that.mtu);case Request_Pause() when pause != null:
return pause(_that.milliseconds);case _:
  return null;

}
}

}

/// @nodoc


class Request_Subscribe extends Request {
  const Request_Subscribe({required this.characteristic}): super._();
  

 final  Characteristic characteristic;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Request_Subscribe&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic);
}

@override
String toString() {
    return 'Request.subscribe(characteristic: $characteristic)';
}


}




/// @nodoc


class Request_Read extends Request {
  const Request_Read({required this.characteristic}): super._();
  

 final  Characteristic characteristic;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Request_Read&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic);
}

@override
String toString() {
    return 'Request.read(characteristic: $characteristic)';
}


}




/// @nodoc


class Request_Write extends Request {
  const Request_Write({required this.characteristic, required this.value, required this.withResponse}): super._();
  

 final  Characteristic characteristic;
 final  Uint8List value;
 final  bool withResponse;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Request_Write&&(identical(other.characteristic, characteristic) || other.characteristic == characteristic)&&const DeepCollectionEquality().equals(other.value, value)&&(identical(other.withResponse, withResponse) || other.withResponse == withResponse));
}


@override
int get hashCode {
    return Object.hash(runtimeType,characteristic,const DeepCollectionEquality().hash(value),withResponse);
}

@override
String toString() {
    return 'Request.write(characteristic: $characteristic, value: $value, withResponse: $withResponse)';
}


}




/// @nodoc


class Request_RequestMtu extends Request {
  const Request_RequestMtu({required this.mtu}): super._();
  

 final  int mtu;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Request_RequestMtu&&(identical(other.mtu, mtu) || other.mtu == mtu));
}


@override
int get hashCode {
    return Object.hash(runtimeType,mtu);
}

@override
String toString() {
    return 'Request.requestMtu(mtu: $mtu)';
}


}




/// @nodoc


class Request_Pause extends Request {
  const Request_Pause({required this.milliseconds}): super._();
  

 final  int milliseconds;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is Request_Pause&&(identical(other.milliseconds, milliseconds) || other.milliseconds == milliseconds));
}


@override
int get hashCode {
    return Object.hash(runtimeType,milliseconds);
}

@override
String toString() {
    return 'Request.pause(milliseconds: $milliseconds)';
}


}




/// @nodoc
mixin _$SessionError {





@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is SessionError);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'SessionError()';
}


}




/// Adds pattern-matching-related methods to [SessionError].
extension SessionErrorPatterns on SessionError {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( SessionError_InvalidUuid value)?  invalidUuid,TResult Function( SessionError_Watch value)?  watch,TResult Function( SessionError_Interrupted value)?  interrupted,required TResult orElse(),}){
final _that = this;
switch (_that) {
case SessionError_InvalidUuid() when invalidUuid != null:
return invalidUuid(_that);case SessionError_Watch() when watch != null:
return watch(_that);case SessionError_Interrupted() when interrupted != null:
return interrupted(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( SessionError_InvalidUuid value)  invalidUuid,required TResult Function( SessionError_Watch value)  watch,required TResult Function( SessionError_Interrupted value)  interrupted,}){
final _that = this;
switch (_that) {
case SessionError_InvalidUuid():
return invalidUuid(_that);case SessionError_Watch():
return watch(_that);case SessionError_Interrupted():
return interrupted(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( SessionError_InvalidUuid value)?  invalidUuid,TResult? Function( SessionError_Watch value)?  watch,TResult? Function( SessionError_Interrupted value)?  interrupted,}){
final _that = this;
switch (_that) {
case SessionError_InvalidUuid() when invalidUuid != null:
return invalidUuid(_that);case SessionError_Watch() when watch != null:
return watch(_that);case SessionError_Interrupted() when interrupted != null:
return interrupted(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String value)?  invalidUuid,TResult Function( String message)?  watch,TResult Function()?  interrupted,required TResult orElse(),}) {final _that = this;
switch (_that) {
case SessionError_InvalidUuid() when invalidUuid != null:
return invalidUuid(_that.value);case SessionError_Watch() when watch != null:
return watch(_that.message);case SessionError_Interrupted() when interrupted != null:
return interrupted();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String value)  invalidUuid,required TResult Function( String message)  watch,required TResult Function()  interrupted,}) {final _that = this;
switch (_that) {
case SessionError_InvalidUuid():
return invalidUuid(_that.value);case SessionError_Watch():
return watch(_that.message);case SessionError_Interrupted():
return interrupted();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String value)?  invalidUuid,TResult? Function( String message)?  watch,TResult? Function()?  interrupted,}) {final _that = this;
switch (_that) {
case SessionError_InvalidUuid() when invalidUuid != null:
return invalidUuid(_that.value);case SessionError_Watch() when watch != null:
return watch(_that.message);case SessionError_Interrupted() when interrupted != null:
return interrupted();case _:
  return null;

}
}

}

/// @nodoc


class SessionError_InvalidUuid extends SessionError {
  const SessionError_InvalidUuid({required this.value}): super._();
  

 final  String value;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is SessionError_InvalidUuid&&(identical(other.value, value) || other.value == value));
}


@override
int get hashCode {
    return Object.hash(runtimeType,value);
}

@override
String toString() {
    return 'SessionError.invalidUuid(value: $value)';
}


}




/// @nodoc


class SessionError_Watch extends SessionError {
  const SessionError_Watch({required this.message}): super._();
  

 final  String message;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is SessionError_Watch&&(identical(other.message, message) || other.message == message));
}


@override
int get hashCode {
    return Object.hash(runtimeType,message);
}

@override
String toString() {
    return 'SessionError.watch(message: $message)';
}


}




/// @nodoc


class SessionError_Interrupted extends SessionError {
  const SessionError_Interrupted(): super._();
  






@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is SessionError_Interrupted);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
    return 'SessionError.interrupted()';
}


}




// dart format on

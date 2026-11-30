if (NOT EXISTS "/home/user/openmcm2/target-priv/debug/build/sdl3-sys-4210b8ed847abcea/out/build/install_manifest.txt")
    message(FATAL_ERROR "Cannot find install manifest: \"/home/user/openmcm2/target-priv/debug/build/sdl3-sys-4210b8ed847abcea/out/build/install_manifest.txt\"")
endif()

file(READ "/home/user/openmcm2/target-priv/debug/build/sdl3-sys-4210b8ed847abcea/out/build/install_manifest.txt" files)
string(REGEX REPLACE "\n" ";" files "${files}")
foreach(file ${files})
    message(STATUS "Uninstalling \"$ENV{DESTDIR}${file}\"")
    execute_process(
        COMMAND /usr/bin/cmake -E remove "$ENV{DESTDIR}${file}"
        OUTPUT_VARIABLE rm_out
        RESULT_VARIABLE rm_retval
    )
    if(NOT ${rm_retval} EQUAL 0)
        message(FATAL_ERROR "Problem when removing \"$ENV{DESTDIR}${file}\"")
    endif (NOT ${rm_retval} EQUAL 0)
endforeach()
